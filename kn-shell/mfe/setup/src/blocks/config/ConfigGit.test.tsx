import { act, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { type ApiHandler, type ApiRequest, apiError, jsonApi, list } from '../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../testing.tsx';
import { ConfigGit } from './ConfigGit.tsx';
import { PUSH_POLL_MS } from './configGit.ts';

const ADMIN = { VIEW_SETUP: true, CUSTOMIZE_APPLICATION: true, MANAGE_CREDENTIALS: true };
const COMMIT = '5c2f0e8f1b0b6c1a9d3e7f4a2b8c6d0e1f2a3b4c';
const JOB = '0190a000-0000-7000-8000-000000000501';
const CANARY = 'ghp_canary-secret-91ab';

const DEFINITIONS: Record<string, Record<string, unknown>> = {
  'config.git.credential': {
    label: 'Git credential',
    writePermission: 'MANAGE_CREDENTIALS',
    schema: {
      type: ['string', 'null'],
      'x-kn-ref': { type: 'credentials', by: 'key', credentialTypes: ['github-token'] },
    },
  },
  'config.git.branch': { writePermission: 'CUSTOMIZE_APPLICATION', schema: { type: 'string' } },
  'config.git.path': { writePermission: 'CUSTOMIZE_APPLICATION', schema: { type: 'string' } },
  'config.git.environment': { writePermission: 'CUSTOMIZE_APPLICATION', schema: { type: 'string' } },
  'config.git.branch-prefix': { writePermission: 'CUSTOMIZE_APPLICATION', schema: { type: 'string' } },
  'config.git.allow-public-repository': { writePermission: 'MANAGE_CREDENTIALS', schema: { type: 'boolean' } },
};

const EFFECTIVE: Record<string, unknown> = {
  'config.git.credential': 'config-repo',
  'config.git.branch': '',
  'config.git.path': '.',
  'config.git.environment': 'dev',
  'config.git.branch-prefix': 'kelta/save/',
  'config.git.allow-public-repository': false,
};

const settings = (values: Record<string, unknown> = EFFECTIVE) =>
  jsonApi(200, {
    data: Object.entries(values).map(([key, value]) => ({
      type: 'effective-settings',
      id: key,
      attributes: { key, value, source: { scope: 'tenant' }, definition: DEFINITIONS[key] },
    })),
    links: { self: '/acme-co/api/admin/settings' },
  });

/** This tenant's own values: the credential and the environment are stored, the rest are defaults. */
const values = () =>
  jsonApi(200, {
    data: [
      {
        type: 'setting-values',
        id: 'v-credential',
        attributes: { key: 'config.git.credential', scope: 'tenant', value: 'config-repo' },
      },
      {
        type: 'setting-values',
        id: 'v-environment',
        attributes: { key: 'config.git.environment', scope: 'tenant', value: 'dev' },
      },
    ],
    links: { self: '/acme-co/api/admin/setting-values' },
  });

const credential = (id: string, name: string, repository: string, active = true) => ({
  type: 'credentials',
  id,
  attributes: {
    name,
    displayName: null,
    credentialType: 'github-token',
    active,
    properties: { apiBaseUrl: 'https://api.github.com', repository },
    secretSet: true,
  },
  links: { self: `/acme-co/api/credentials/${id}` },
});

const CREDENTIALS = [
  credential('c1', 'config-repo', 'acme/config'),
  credential('c2', 'other-repo', 'acme/other', false),
];

const pushRow = (id: string, attributes: Record<string, unknown>, requester = 'u1') => ({
  type: 'config-git-pushes',
  id,
  attributes: {
    title: null,
    status: 'SUCCEEDED',
    outcome: null,
    errorCode: null,
    environment: 'dev',
    credential: 'config-repo',
    repository: 'acme/config',
    baseBranch: 'main',
    baseCommit: COMMIT,
    branch: 'kelta/save/dev',
    commit: null,
    pullRequestNumber: null,
    pullRequestUrl: null,
    written: null,
    removed: null,
    unchanged: null,
    attempts: 1,
    queuedAt: '2026-11-09T10:00:00Z',
    startedAt: null,
    contentSentAt: null,
    finishedAt: null,
    ...attributes,
  },
  relationships: { requestedBy: { data: { type: 'users', id: requester } } },
  links: { self: `/acme-co/api/config-git-pushes/${id}` },
});

const pushes = (rows: unknown[], included: unknown[] = []) =>
  jsonApi(200, {
    data: rows,
    included,
    meta: { page: { number: 1, size: 20, total: rows.length, totalPages: 1 } },
    links: { self: '/acme-co/api/config-git-pushes', next: null },
  });

function setup(
  options: {
    readonly routes?: Record<string, ApiHandler>;
    readonly system?: Record<string, boolean>;
    readonly props?: Record<string, unknown>;
  } = {},
) {
  const writes: ApiRequest[] = [];
  const record =
    (answer: ApiHandler): ApiHandler =>
    (request) => {
      writes.push(request);
      return answer(request);
    };
  const routes: Record<string, ApiHandler> = {
    'GET /api/admin/settings': () => settings(),
    'GET /api/admin/setting-values': values,
    'GET /api/credentials': () => list(CREDENTIALS, '/api/credentials'),
    'GET /api/config-git-pushes': () => pushes([]),
    'POST /api/admin/setting-values': () => jsonApi(201, { data: { type: 'setting-values', id: 'v-new' } }),
    'PATCH /api/admin/setting-values/v-credential': () => jsonApi(200, { data: { type: 'setting-values', id: 'v' } }),
    'PATCH /api/admin/setting-values/v-environment': () => jsonApi(200, { data: { type: 'setting-values', id: 'v' } }),
    'POST /api/config-git-pushes': () => jsonApi(201, { data: pushRow('p-new', { status: 'QUEUED' }) }),
    ...options.routes,
  };
  const view = renderBlock(ConfigGit, options.props ?? {}, {
    system: options.system ?? ADMIN,
    api: Object.fromEntries(
      Object.entries(routes).map(([key, handler]) => [key, key.startsWith('GET ') ? handler : record(handler)]),
    ),
  });
  return { ...view, writes };
}

const gets = (requests: readonly ApiRequest[], path: string) =>
  requests.filter((request) => request.method === 'GET' && request.path === path);

afterEach(() => {
  vi.useRealTimers();
});

describe('kn.config-git: the connection', () => {
  it('shows the six settings, offers github-token credentials by name and the chosen one’s destination', async () => {
    const { requests } = setup();
    const form = await screen.findByTestId('config-git-connection-form');
    const select = within(form).getByTestId('config-git-credential') as HTMLSelectElement;
    expect(select).toHaveValue('config-repo');
    expect([...select.options].map((option) => [option.value, option.textContent])).toEqual([
      ['', 'Not connected'],
      ['config-repo', 'config-repo (config-repo)'],
      ['other-repo', 'other-repo (other-repo, inactive)'],
    ]);
    expect(within(form).getByTestId('config-git-branch')).toHaveValue('');
    expect(within(form).getByTestId('config-git-path')).toHaveValue('.');
    expect(within(form).getByTestId('config-git-environment')).toHaveValue('dev');
    expect(within(form).getByTestId('config-git-branch-prefix')).toHaveValue('kelta/save/');
    expect(within(form).getByTestId('config-git-allow-public-repository')).toHaveAttribute('aria-checked', 'false');
    expect(within(form).getByTestId('config-git-credential-destination-repository')).toHaveTextContent('acme/config');
    expect(within(form).getByTestId('config-git-credential-destination-api-base-url')).toHaveTextContent(
      'https://api.github.com',
    );
    expect(gets(requests, '/api/admin/settings')[0]?.query.get('filter[key][in]')).toBe(
      'config.git.credential,config.git.branch,config.git.path,config.git.environment,config.git.branch-prefix,config.git.allow-public-repository',
    );
    expect(gets(requests, '/api/credentials')[0]?.query.get('filter[credentialType][in]')).toBe('github-token');
    expect(within(form).getByTestId('config-git-connection-save')).toBeDisabled();
  });

  it('saves only the changed settings as tenant values, the credential first', async () => {
    const { user, writes } = setup();
    const form = await screen.findByTestId('config-git-connection-form');
    await user.selectOptions(within(form).getByTestId('config-git-credential'), 'other-repo');
    expect(within(form).getByTestId('config-git-credential-destination-repository')).toHaveTextContent('acme/other');
    await user.type(within(form).getByTestId('config-git-branch'), 'main');
    await user.click(within(form).getByTestId('config-git-allow-public-repository'));
    await user.click(within(form).getByTestId('config-git-connection-save'));
    expect(await screen.findByTestId('config-git-connection-notice')).toHaveTextContent('Connection saved');
    expect(writes.map((write) => [write.method, write.path, write.body])).toEqual([
      [
        'PATCH',
        '/api/admin/setting-values/v-credential',
        { data: { type: 'setting-values', id: 'v-credential', attributes: { value: 'other-repo' } } },
      ],
      [
        'POST',
        '/api/admin/setting-values',
        { data: { type: 'setting-values', attributes: { key: 'config.git.branch', scope: 'tenant', value: 'main' } } },
      ],
      [
        'POST',
        '/api/admin/setting-values',
        {
          data: {
            type: 'setting-values',
            attributes: { key: 'config.git.allow-public-repository', scope: 'tenant', value: true },
          },
        },
      ],
    ]);
  });

  it('not connected stores null', async () => {
    const { user, writes } = setup();
    const form = await screen.findByTestId('config-git-connection-form');
    await user.selectOptions(within(form).getByTestId('config-git-credential'), '');
    await user.click(within(form).getByTestId('config-git-connection-save'));
    await waitFor(() => expect(writes).toHaveLength(1));
    expect(writes[0]?.body).toEqual({
      data: { type: 'setting-values', id: 'v-credential', attributes: { value: null } },
    });
  });

  it('a refused value shows at its control and stops the save', async () => {
    const { user, writes } = setup({
      routes: {
        'POST /api/admin/setting-values': () => apiError(400, 'pattern', 'no', '/data/attributes/value'),
      },
    });
    const form = await screen.findByTestId('config-git-connection-form');
    await user.type(within(form).getByTestId('config-git-branch'), 'a..b');
    await user.type(within(form).getByTestId('config-git-path'), 'x');
    await user.click(within(form).getByTestId('config-git-connection-save'));
    const branch = within(form).getByTestId('config-git-branch');
    await waitFor(() => expect(branch).toHaveAttribute('aria-invalid', 'true'));
    expect(form).toHaveTextContent('Not a branch name git accepts');
    expect(writes).toHaveLength(1);
    expect(screen.queryByTestId('config-git-connection-notice')).toBeNull();
    expect(branch).toHaveValue('a..b');
  });

  it.each([
    ['DESTRUCTIVE_NEEDS_SESSION', 'only in a signed-in session'],
    ['FORBIDDEN', 'needs the permission to manage credentials'],
  ])('a 403 %s is the form’s error', async (code, text) => {
    const { user } = setup({
      routes: { 'PATCH /api/admin/setting-values/v-credential': () => apiError(403, code) },
    });
    const form = await screen.findByTestId('config-git-connection-form');
    await user.selectOptions(within(form).getByTestId('config-git-credential'), 'other-repo');
    await user.click(within(form).getByTestId('config-git-connection-save'));
    expect(await screen.findByTestId('config-git-connection-error')).toHaveTextContent(text);
  });

  it('without the definition’s write permission the credential and the public flag are read-only', async () => {
    setup({ system: { VIEW_SETUP: true, CUSTOMIZE_APPLICATION: true } });
    const form = await screen.findByTestId('config-git-connection-form');
    expect(within(form).getByTestId('config-git-credential')).toBeDisabled();
    expect(within(form).getByTestId('config-git-allow-public-repository')).toBeDisabled();
    expect(within(form).getByTestId('config-git-branch')).toBeEnabled();
  });

  it('credentials the caller may not read leave the stored name and no destination', async () => {
    setup({ routes: { 'GET /api/credentials': () => apiError(403, 'FORBIDDEN') } });
    const form = await screen.findByTestId('config-git-connection-form');
    const select = within(form).getByTestId('config-git-credential') as HTMLSelectElement;
    expect([...select.options].map((option) => option.value)).toEqual(['', 'config-repo']);
    expect(within(form).getByTestId('config-git-credential-destination')).toHaveTextContent('not shown');
    expect(screen.getByTestId('config-git-destination-repository')).toHaveTextContent('not shown');
  });
});

describe('kn.config-git: save to git', () => {
  it('shows the destination, then posts the title; the new row heads the list', async () => {
    const queued = pushRow('p-new', { status: 'QUEUED', title: 'Add the invoice flow' });
    const rows: unknown[] = [pushRow('p-old', { outcome: 'NO_CHANGES' })];
    const { user, writes } = setup({
      routes: {
        'GET /api/config-git-pushes': () => pushes(rows),
        'POST /api/config-git-pushes': () => {
          rows.unshift(queued);
          return jsonApi(201, { data: queued });
        },
      },
    });
    const summary = await screen.findByTestId('config-git-destination');
    expect(within(summary).getByTestId('config-git-destination-repository')).toHaveTextContent('acme/config');
    expect(within(summary).getByTestId('config-git-destination-base-branch')).toHaveTextContent(
      "The repository's default branch",
    );
    expect(within(summary).getByTestId('config-git-destination-save-branch')).toHaveTextContent('kelta/save/dev');
    await user.click(screen.getByTestId('config-git-save'));
    const dialog = await screen.findByTestId('config-git-save-dialog');
    expect(within(dialog).getByTestId('config-git-save-target-repository')).toHaveTextContent('acme/config');
    expect(within(dialog).getByTestId('config-git-save-target-save-branch')).toHaveTextContent('kelta/save/dev');
    expect(writes).toEqual([]);
    await user.type(within(dialog).getByTestId('config-git-title'), 'Add the invoice flow');
    await user.click(within(dialog).getByTestId('config-git-save-confirm'));
    expect(await screen.findByTestId('config-git-save-notice')).toHaveTextContent('Save queued');
    expect(writes.map((write) => [write.method, write.path, write.body])).toEqual([
      [
        'POST',
        '/api/config-git-pushes',
        { data: { type: 'config-git-pushes', attributes: { title: 'Add the invoice flow' } } },
      ],
    ]);
    const first = await screen.findByTestId('config-git-push-0');
    expect(first).toHaveAttribute('data-id', 'p-new');
    expect(first).toHaveTextContent('Queued');
  });

  it('a save without a title sends no attributes; the base branch shows when set', async () => {
    const { user, writes } = setup({
      routes: { 'GET /api/admin/settings': () => settings({ ...EFFECTIVE, 'config.git.branch': 'release/1.x' }) },
    });
    expect(await screen.findByTestId('config-git-destination-base-branch')).toHaveTextContent('release/1.x');
    await user.click(screen.getByTestId('config-git-save'));
    await user.click(await screen.findByTestId('config-git-save-confirm'));
    await waitFor(() => expect(writes).toHaveLength(1));
    expect(writes[0]?.body).toEqual({ data: { type: 'config-git-pushes' } });
  });

  it('a title over 200 characters or with a line break cannot be sent', async () => {
    const { user } = setup();
    await user.click(await screen.findByTestId('config-git-save'));
    const dialog = await screen.findByTestId('config-git-save-dialog');
    const title = within(dialog).getByTestId('config-git-title');
    await user.click(title);
    await user.paste('x'.repeat(201));
    expect(within(dialog).getByTestId('config-git-save-confirm')).toBeDisabled();
    expect(dialog).toHaveTextContent('At most 200 characters, on one line.');
  });

  it.each([
    [409, 'CONFIG_GIT_NOT_CONFIGURED', 'no git connection is configured'],
    [409, 'CONFIG_GIT_PUSH_IN_PROGRESS', 'A save is still in progress'],
    [403, 'FORBIDDEN', 'needs the permission to export it'],
  ])('a %i %s shows its own message', async (status, code, text) => {
    const { user, requests } = setup({
      routes: {
        'POST /api/config-git-pushes': () =>
          jsonApi(status, {
            errors: [{ status: String(status), code, detail: code, meta: { requestId: 'r1', pushId: 'p-live' } }],
          }),
      },
    });
    await user.click(await screen.findByTestId('config-git-save'));
    await user.click(await screen.findByTestId('config-git-save-confirm'));
    const failure = await screen.findByTestId('config-git-save-error');
    expect(failure).toHaveTextContent(text);
    expect(failure).not.toHaveTextContent(code);
    if (code === 'CONFIG_GIT_PUSH_IN_PROGRESS') {
      await waitFor(() => expect(gets(requests, '/api/config-git-pushes').length).toBeGreaterThan(1));
    }
  });

  it('without a connection the action is disabled and says why', async () => {
    setup({ routes: { 'GET /api/admin/settings': () => settings({ ...EFFECTIVE, 'config.git.credential': null }) } });
    expect(await screen.findByTestId('config-git-save')).toBeDisabled();
    expect(screen.getByTestId('config-git-not-connected')).toHaveTextContent('Connect a credential first');
  });
});

describe('kn.config-git: the saves', () => {
  it('shows each push’s status, outcome or code, link, counts, requester and finish', async () => {
    const { requests } = setup({
      routes: {
        'GET /api/config-git-pushes': () =>
          pushes(
            [
              pushRow('p3', {
                status: 'SUCCEEDED',
                outcome: 'COMMITTED',
                title: 'Add the invoice flow',
                pullRequestNumber: 12,
                pullRequestUrl: 'https://github.com/acme/config/pull/12',
                written: 3,
                removed: 1,
                unchanged: 214,
                finishedAt: '2026-11-09T10:00:02Z',
              }),
              pushRow('p2', { status: 'FAILED', errorCode: 'GIT_BRANCH_MOVED', finishedAt: '2026-11-09T09:00:02Z' }),
              pushRow('p1', {
                status: 'SUCCEEDED',
                outcome: 'NO_CHANGES',
                pullRequestNumber: 11,
                pullRequestUrl: 'https://github.com/acme/config/pull/11',
                written: 0,
                removed: 0,
                unchanged: 218,
              }),
              pushRow('p0', {
                status: 'SUCCEEDED',
                outcome: 'COMMITTED',
                pullRequestNumber: 10,
                pullRequestUrl: 'https://elsewhere.example.com/someone/else/pull/10',
              }),
            ],
            [{ type: 'users', id: 'u1', attributes: { email: 'ada@example.com' } }],
          ),
      },
    });
    const committed = await screen.findByTestId('config-git-push-0');
    expect(committed).toHaveTextContent('Succeeded');
    expect(committed).toHaveTextContent('Add the invoice flow');
    expect(committed).toHaveTextContent('Committed');
    expect(committed).toHaveTextContent('3 written, 1 removed, 214 unchanged');
    expect(committed).toHaveTextContent('ada@example.com');
    const link = within(committed).getByTestId('config-git-pull-request');
    expect(link).toHaveAttribute('href', 'https://github.com/acme/config/pull/12');
    expect(link).toHaveAttribute('target', '_blank');
    expect(link).toHaveAttribute('rel', 'noopener noreferrer');
    expect(link).toHaveTextContent('#12');

    const moved = screen.getByTestId('config-git-push-1');
    expect(moved).toHaveTextContent('Failed');
    expect(moved).toHaveTextContent('GIT_BRANCH_MOVED');
    expect(moved).toHaveTextContent('merge or close its pull request and delete the save branch');
    expect(within(moved).queryByTestId('config-git-pull-request')).toBeNull();

    const unchanged = screen.getByTestId('config-git-push-2');
    expect(unchanged).toHaveTextContent('No changes');
    expect(within(unchanged).getByTestId('config-git-pull-request')).toHaveTextContent('#11 (closed)');

    // A link that is not this row's repository and number is no link.
    expect(within(screen.getByTestId('config-git-push-3')).queryByTestId('config-git-pull-request')).toBeNull();

    const read = gets(requests, '/api/config-git-pushes')[0];
    expect(read?.query.get('sort')).toBe('-queuedAt');
    expect(read?.query.get('include')).toBe('requestedBy');
    expect(read?.query.get('page[number]')).toBe('1');
    expect(document.body.innerHTML).not.toContain(CANARY);
  });

  it('a live push is read again until it is final, then the reads stop', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    let state = 'RUNNING';
    const { requests } = setup({
      routes: {
        'GET /api/config-git-pushes': () =>
          pushes([
            pushRow('p1', {
              status: state,
              outcome: state === 'SUCCEEDED' ? 'COMMITTED' : null,
              ...(state === 'SUCCEEDED' ? { written: 1, removed: 0, unchanged: 5 } : {}),
            }),
          ]),
      },
    });
    expect(await screen.findByTestId('config-git-push-0')).toHaveAttribute('data-status', 'RUNNING');
    const before = gets(requests, '/api/config-git-pushes').length;
    state = 'SUCCEEDED';
    await act(() => vi.advanceTimersByTimeAsync(PUSH_POLL_MS + 10));
    await waitFor(() => expect(screen.getByTestId('config-git-push-0')).toHaveAttribute('data-status', 'SUCCEEDED'));
    const final = gets(requests, '/api/config-git-pushes').length;
    expect(final).toBeGreaterThan(before);
    await act(() => vi.advanceTimersByTimeAsync(PUSH_POLL_MS * 3));
    expect(gets(requests, '/api/config-git-pushes').length).toBe(final);
  });

  it('the reads stop when the block unmounts', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const { requests, unmount } = setup({
      routes: { 'GET /api/config-git-pushes': () => pushes([pushRow('p1', { status: 'QUEUED' })]) },
    });
    await screen.findByTestId('config-git-push-0');
    await act(() => vi.advanceTimersByTimeAsync(PUSH_POLL_MS + 10));
    await waitFor(() => expect(gets(requests, '/api/config-git-pushes').length).toBeGreaterThan(1));
    unmount();
    const count = gets(requests, '/api/config-git-pushes').length;
    await act(() => vi.advanceTimersByTimeAsync(PUSH_POLL_MS * 3));
    expect(gets(requests, '/api/config-git-pushes').length).toBe(count);
  });

  it('an empty list says nothing was saved', async () => {
    setup();
    expect(await screen.findByTestId('config-git-pushes-empty')).toHaveTextContent('Nothing has been saved');
  });
});

describe('kn.config-git: drift', () => {
  const run = (attributes: Record<string, unknown>) =>
    list(
      [
        {
          type: 'job-runs',
          id: 'r1',
          attributes: {
            status: 'SUCCEEDED',
            finishedAt: '2026-11-09T04:41:10Z',
            errorCode: null,
            errorDetail: null,
            output: {
              configured: true,
              inSync: false,
              environment: 'dev',
              repository: 'acme/config',
              baseBranch: 'main',
              commit: COMMIT,
              written: 2,
              removed: 1,
              unchanged: 215,
            },
            ...attributes,
          },
        },
      ],
      '/api/job-runs',
    );
  const DRIFT = {
    'GET /api/scheduled-jobs': () =>
      list([{ type: 'scheduled-jobs', id: JOB, attributes: { name: 'config-git-drift' } }], '/api/scheduled-jobs'),
    'GET /api/job-runs': () => run({}),
  };

  it('is absent without MANAGE_WORKFLOWS, and nothing is requested', async () => {
    const { requests } = setup({ routes: DRIFT });
    await screen.findByTestId('config-git-connection-form');
    await screen.findByTestId('config-git-pushes');
    expect(screen.queryByTestId('config-git-drift')).toBeNull();
    expect(
      requests.filter((request) => request.path === '/api/scheduled-jobs' || request.path === '/api/job-runs'),
    ).toEqual([]);
  });

  it('shows the latest run of config-git-drift with a link to its scheduled job', async () => {
    const { requests } = setup({
      routes: DRIFT,
      system: { ...ADMIN, MANAGE_WORKFLOWS: true },
      props: { scheduledJobRoute: 'core.resources.record' },
    });
    const drift = await screen.findByTestId('config-git-drift-run');
    expect(drift).toHaveAttribute('data-status', 'SUCCEEDED');
    expect(within(drift).getByTestId('config-git-drift-in-sync')).toHaveTextContent('Differs from git');
    expect(within(drift).getByTestId('config-git-drift-counts')).toHaveTextContent(
      '2 to write, 1 to remove, 215 unchanged',
    );
    expect(drift).toHaveTextContent('acme/config');
    expect(drift).toHaveTextContent(COMMIT.slice(0, 12));
    expect(screen.getByTestId('config-git-drift-job')).toHaveAttribute(
      'href',
      `/acme-co/resources/scheduled-jobs/${JOB}`,
    );
    expect(gets(requests, '/api/scheduled-jobs')[0]?.query.get('filter[name][eq]')).toBe('config-git-drift');
    const runs = gets(requests, '/api/job-runs')[0];
    expect(runs?.query.get('filter[scheduledJob][eq]')).toBe(JOB);
    expect(runs?.query.get('sort')).toBe('-queuedAt');
    expect(runs?.query.get('page[size]')).toBe('1');
  });

  it('a failed run shows its code; without the route prop there is no link', async () => {
    setup({
      routes: {
        ...DRIFT,
        'GET /api/job-runs': () =>
          run({ status: 'FAILED', errorCode: 'HANDLER_FAILED', errorDetail: 'REJECTED', output: null }),
      },
      system: { ...ADMIN, MANAGE_WORKFLOWS: true },
    });
    const drift = await screen.findByTestId('config-git-drift-run');
    expect(drift).toHaveTextContent('Failed');
    expect(within(drift).getByTestId('config-git-drift-failure')).toHaveTextContent('refused the credential');
    expect(screen.queryByTestId('config-git-drift-job')).toBeNull();
  });

  it('an in-sync run says so', async () => {
    setup({
      routes: {
        ...DRIFT,
        'GET /api/job-runs': () =>
          run({
            output: {
              configured: true,
              inSync: true,
              environment: 'dev',
              repository: 'acme/config',
              baseBranch: 'main',
              commit: COMMIT,
              written: 0,
              removed: 0,
              unchanged: 218,
            },
          }),
      },
      system: { ...ADMIN, MANAGE_WORKFLOWS: true },
    });
    expect(await screen.findByTestId('config-git-drift-in-sync')).toHaveTextContent('In sync');
  });

  it('a run without a connection says it was not configured', async () => {
    setup({
      routes: { ...DRIFT, 'GET /api/job-runs': () => run({ output: { configured: false } }) },
      system: { ...ADMIN, MANAGE_WORKFLOWS: true },
    });
    expect(await screen.findByTestId('config-git-drift-output')).toHaveTextContent('No connection was configured');
  });

  it('no run yet says so', async () => {
    setup({
      routes: { ...DRIFT, 'GET /api/job-runs': () => list([], '/api/job-runs') },
      system: { ...ADMIN, MANAGE_WORKFLOWS: true },
    });
    expect(await screen.findByText('Drift has not run yet.')).toBeInTheDocument();
  });

  it('no scheduled job says so', async () => {
    const { requests } = setup({
      routes: { ...DRIFT, 'GET /api/scheduled-jobs': () => list([], '/api/scheduled-jobs') },
      system: { ...ADMIN, MANAGE_WORKFLOWS: true },
    });
    expect(await screen.findByText('The drift job is not scheduled.')).toBeInTheDocument();
    expect(gets(requests, '/api/job-runs')).toEqual([]);
  });
});
