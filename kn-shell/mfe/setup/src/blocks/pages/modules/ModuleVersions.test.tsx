import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { type ApiRequest, jsonApi, list } from '../../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../../testing.tsx';
import {
  installResource,
  MODULE_ADMIN,
  MODULE_ROWS,
  NEXT_VERSION_ID,
  ROUTES,
  VERSION_ID,
  versionResource,
} from './fixtures.ts';
import { ModuleVersions } from './ModuleVersions.tsx';

const OLD_ID = '0193f6d4-0000-7000-8000-00000000000a';
const OTHER_ID = '0193f6d4-0000-7000-8000-00000000000b';
const DIST_ID = '0193f6d4-0000-7000-8000-00000000000c';

function setup(
  scope: 'tenant' | 'platform',
  api: Record<string, (request: ApiRequest) => Response>,
  installs: readonly unknown[] = [],
) {
  return renderBlock(
    ModuleVersions,
    { scope, routes: { install: ROUTES.install, upgrade: ROUTES.upgrade, version: ROUTES.version } },
    {
      rows: MODULE_ROWS,
      system: MODULE_ADMIN,
      api: { 'GET /api/tenant-modules': () => list(installs, '/api/tenant-modules'), ...api },
    },
  );
}

const VERSIONS = [
  versionResource({ version: '1.2.0' }, VERSION_ID),
  versionResource({ moduleId: 'acc-zeta', name: 'Zeta', version: '0.1.0' }, OTHER_ID),
  versionResource({ version: '1.10.0' }, NEXT_VERSION_ID),
  versionResource({ version: '1.0.0' }, OLD_ID),
];

describe('kn.module-versions (kn-dev spec p4/09 C8)', () => {
  it('groups by module, newest first', async () => {
    setup('tenant', { 'GET /api/module-versions': () => list(VERSIONS, '/api/module-versions') });
    const group = await screen.findByTestId('module-group-acc-billing');
    const ids = within(group)
      .getAllByRole('listitem')
      .map((item) => item.getAttribute('data-testid'));
    expect(ids).toEqual([
      `module-version-${NEXT_VERSION_ID}`,
      `module-version-${VERSION_ID}`,
      `module-version-${OLD_ID}`,
    ]);
    const groups = screen.getAllByTestId(/^module-group-/).map((item) => item.getAttribute('data-testid'));
    expect(groups).toEqual(['module-group-acc-billing', 'module-group-acc-zeta']);
    const row = screen.getByTestId(`module-version-${VERSION_ID}`);
    expect(row).toHaveTextContent('Billing');
    expect(row).toHaveTextContent('tenant');
    expect(row).toHaveTextContent('fetched');
    expect(row).toHaveTextContent('cccccccccccc');
  });

  it('field errors at their pointers', async () => {
    const refusals = [
      {
        errors: [
          {
            status: '502',
            code: 'MODULE_FETCH_FAILED',
            detail: "The module's host did not answer with the file",
            meta: { file: 'kn-module.json', reason: 'STATUS', status: 404 },
          },
        ],
      },
      {
        errors: [
          {
            status: '422',
            code: 'MODULE_DIGEST_MISMATCH',
            detail: 'A fetched file differs from its pinned digest',
            source: { pointer: '/data/attributes/sha256' },
            meta: { file: 'kn-module.json', expected: 'aa', actual: 'bb' },
          },
        ],
      },
      {
        errors: [
          {
            status: '422',
            code: 'INVALID_MANIFEST',
            detail: 'must match the pattern',
            meta: { pointer: '/id', constraint: 'pattern' },
          },
          {
            status: '422',
            code: 'INVALID_MANIFEST',
            detail: 'is required',
            meta: { pointer: '/package', constraint: 'required' },
          },
        ],
      },
      { errors: [{ status: '429', code: 'MODULE_FETCH_TOO_SOON', detail: 'Too many fetches' }] },
    ];
    const statuses = [502, 422, 422, 429];
    const view = setup('tenant', {
      'GET /api/module-versions': () => list([], '/api/module-versions'),
      'POST /api/module-versions': () => jsonApi(statuses.shift() as number, refusals.shift()),
    });
    await screen.findByTestId('module-versions-empty');
    await view.user.type(screen.getByTestId('module-versions-url'), 'https://modules.example.com/kn-module.json');
    await view.user.type(screen.getByTestId('module-versions-sha256'), 'aa');
    await view.user.click(screen.getByTestId('module-versions-fetch'));
    const error = await screen.findByTestId('module-versions-fetch-error');
    expect(error).toHaveTextContent('the host answered with status 404');
    expect(error).toHaveTextContent('kn-module.json');
    expect(view.requests.find((request) => request.method === 'POST')?.body).toEqual({
      data: {
        type: 'module-versions',
        attributes: { url: 'https://modules.example.com/kn-module.json', sha256: 'aa' },
      },
    });
    await view.user.click(screen.getByTestId('module-versions-fetch'));
    await waitFor(() => expect(screen.queryByTestId('module-versions-fetch-error')).toBeNull());
    expect(await screen.findByText(/expected aa, got bb/)).toBeVisible();
    await view.user.click(screen.getByTestId('module-versions-fetch'));
    await waitFor(() =>
      expect(screen.getByTestId('module-versions-fetch-error')).toHaveTextContent('/id: must match the pattern'),
    );
    expect(screen.getByTestId('module-versions-fetch-error')).toHaveTextContent('/package: is required');
    await view.user.click(screen.getByTestId('module-versions-fetch'));
    await waitFor(() =>
      expect(screen.getByTestId('module-versions-fetch-error')).toHaveTextContent('Too many fetches'),
    );
    expect(view.router.state.location.pathname).toBe('/');
  });

  it("install, upgrade and installed by the tenant's installs", async () => {
    let stored = VERSIONS;
    const view = setup(
      'tenant',
      {
        'GET /api/module-versions': () => list(stored, '/api/module-versions'),
        [`DELETE /api/module-versions/${OLD_ID}`]: () => {
          stored = stored.filter((version) => version.id !== OLD_ID);
          return jsonApi(204);
        },
        'POST /api/module-versions': () => jsonApi(201, { data: versionResource({ moduleId: 'acc-new' }, DIST_ID) }),
      },
      [installResource({ version: '1.2.0' })],
    );
    expect(await screen.findByTestId(`module-version-${VERSION_ID}-installed`)).toBeVisible();
    expect(screen.getByTestId(`module-version-${NEXT_VERSION_ID}-upgrade`)).toBeVisible();
    expect(screen.queryByTestId(`module-version-${OLD_ID}-upgrade`)).toBeNull();
    expect(screen.queryByTestId(`module-version-${OLD_ID}-install`)).toBeNull();
    expect(screen.getByTestId(`module-version-${OTHER_ID}-install`)).toBeVisible();
    // The installed version cannot be deleted; another one is, after a confirm naming it.
    expect(screen.queryByTestId(`module-version-${VERSION_ID}-delete`)).toBeNull();
    await view.user.click(screen.getByTestId(`module-version-${OLD_ID}-delete`));
    expect(await screen.findByTestId('confirm-dialog-target')).toHaveTextContent('acc-billing 1.0.0');
    await view.user.click(screen.getByTestId('module-version-confirm'));
    await waitFor(() => expect(screen.queryByTestId(`module-version-${OLD_ID}`)).toBeNull());
    // A fetched version opens its install plan.
    await view.user.type(screen.getByTestId('module-versions-url'), 'https://modules.example.com/new/kn-module.json');
    await view.user.click(screen.getByTestId('module-versions-fetch'));
    await waitFor(() => expect(view.router.state.location.pathname).toBe(`/setup/modules/install/${DIST_ID}`));
  });

  it('no withdraw or delete on a distribution version', async () => {
    let withdrawn = false;
    const registry = () => [
      versionResource(
        { moduleId: 'kn-notify', name: 'Notify', source: 'platform', origin: 'distribution', tier: 'system' },
        DIST_ID,
      ),
      versionResource({ source: 'platform', origin: 'registered', withdrawn }, VERSION_ID),
    ];
    const view = setup('platform', {
      'GET /api/admin/module-versions': () => list(registry(), '/api/admin/module-versions'),
      [`PATCH /api/admin/module-versions/${VERSION_ID}`]: (request) => {
        withdrawn = (request.body as { data: { attributes: { withdrawn: boolean } } }).data.attributes.withdrawn;
        return jsonApi(200, { data: registry()[1] });
      },
      'POST /api/admin/module-versions': () => jsonApi(201, { data: registry()[1] }),
    });
    await screen.findByTestId(`module-version-${DIST_ID}`);
    expect(screen.queryByTestId(`module-version-${DIST_ID}-withdraw`)).toBeNull();
    expect(screen.queryByTestId(`module-version-${DIST_ID}-delete`)).toBeNull();
    expect(screen.getByTestId(`module-version-${VERSION_ID}-delete`)).toBeVisible();
    await view.user.click(screen.getByTestId(`module-version-${VERSION_ID}-withdraw`));
    expect(await screen.findByTestId('confirm-dialog-target')).toHaveTextContent('acc-billing 1.0.0');
    await view.user.click(screen.getByTestId('module-version-confirm'));
    expect(await screen.findByTestId(`module-version-${VERSION_ID}-withdrawn`)).toBeVisible();
    expect(screen.getByTestId(`module-version-${VERSION_ID}-restore`)).toBeVisible();
    // A registration opens no install plan, and shows no UI disclosure (kn-dev spec p4/16 C15).
    await view.user.type(screen.getByTestId('module-versions-url'), 'https://modules.example.com/kn-module.json');
    await view.user.click(screen.getByTestId('module-versions-fetch'));
    await waitFor(() => expect(screen.getByTestId('module-versions-url')).toHaveValue(''));
    expect(screen.queryByTestId('module-versions-disclosure')).toBeNull();
    expect(view.router.state.location.pathname).toBe('/');
    expect(view.requests.some((request) => request.path === '/api/tenant-modules')).toBe(false);
  });
});
