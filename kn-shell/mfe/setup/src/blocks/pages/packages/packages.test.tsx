import { ApiError, type BundleManifest, MAX_READ_RETRIES, MAX_RETRY_WAIT_MS, packBundle } from '@kn/sdk';
import { act, screen, waitFor } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import type { UiRouteRow } from '../../../../../../src/boot/loads.ts';
import {
  type ApiRequest,
  apiError,
  jsonApi,
  list,
  liveWatches,
  SEED_ROUTES,
  viewRender,
} from '../../../../../../src/testing/shell.tsx';
import { renderBlock, renderSetup, SETUP_CHROME_DEFINITION } from '../../../testing.tsx';
import { applyBlock, readPlan, retryBusy } from './model.ts';
import { Packages } from './Packages.tsx';

const DIGEST = 'a'.repeat(64);
const MANIFEST: BundleManifest = { formatVersion: 1, name: 'crm', version: '1.0.0', title: 'CRM', requires: {} };
const TREE = [
  { path: 'config-tree.json', content: '{}' },
  { path: 'collections/k~accounts.json', content: '{}' },
];

const step = (action: string, key: string, destructive = false) => ({
  action,
  type: 'collections',
  key,
  destructive,
  blocked: false,
  sharedLock: false,
  ddl: [],
  cascade: [],
  changes: [],
});

const planAttributes = (overrides: Record<string, unknown> = {}) => ({
  digest: DIGEST,
  treeDigest: DIGEST,
  baseDigest: DIGEST,
  environment: 'default',
  mode: 'merge',
  empty: false,
  destructive: false,
  touchesAdministrators: false,
  selfLockout: false,
  steps: [step('create', 'accounts'), step('keep-modified', 'contacts')],
  access: [],
  blocked: [],
  unwritable: [],
  bundle: {
    name: 'crm',
    version: '1.0.0',
    installedVersion: null,
    digest: DIGEST,
    install: true,
    seed: { create: 2, keep: 0, keepDeleted: 0, record: 0 },
  },
  ...overrides,
});

const plan = (overrides: Record<string, unknown> = {}) =>
  jsonApi(200, { data: { type: 'config-plans', id: DIGEST, attributes: planAttributes(overrides) } });

const applyRow = (outcome: string) => ({
  type: 'config-applies',
  id: '0190a000-0000-7000-8000-000000000401',
  attributes: {
    outcome,
    errorCode: null,
    startedAt: '2026-11-07T03:00:00Z',
    actorId: 'u1',
    bundle: { name: 'crm', version: '1.0.0' },
  },
});

async function bundleFile(): Promise<File> {
  const seed = [{ collection: 'accounts', key: 'acme', attributes: { name: 'Acme' } }];
  return new File([(await packBundle(MANIFEST, TREE, seed)) as BlobPart], 'crm-1.0.0.kn-bundle.tgz');
}

function setup(api: Record<string, (request: ApiRequest) => Response>) {
  return renderBlock(
    Packages,
    {},
    { api: { 'GET /api/admin/config/applies': () => list([], '/api/admin/config/applies'), ...api } },
  );
}

describe('packages (kn-dev spec p2/36 R23, R24)', () => {
  it('reads the plan apart: destructive steps, kept changes, the rest', () => {
    const read = readPlan(
      planAttributes({ steps: [step('delete', 'old', true), step('adopt', 'a'), step('create', 'b')] }),
    );
    expect(read?.destructive.map((s) => s.key)).toEqual(['old']);
    expect(read?.conflicts.map((s) => s.key)).toEqual(['a']);
    expect(read?.steps.map((s) => s.key)).toEqual(['b']);
    expect(readPlan({})).toBeNull();
  });

  it('never applies while the plan is stale, blocked, empty or unticked', () => {
    const base = readPlan(planAttributes());
    const destructive = readPlan(planAttributes({ steps: [step('delete', 'old', true)] }));
    expect(applyBlock(null, false, false)).toBe('no-plan');
    expect(applyBlock(base, true, true)).toBe('stale');
    expect(applyBlock(readPlan(planAttributes({ blocked: [{ type: 'collections', key: 'x' }] })), false, true)).toBe(
      'blocked',
    );
    expect(applyBlock(readPlan(planAttributes({ empty: true })), false, true)).toBe('empty');
    expect(applyBlock(destructive, false, false)).toBe('tick');
    expect(applyBlock(destructive, false, true)).toBeNull();
    expect(applyBlock(base, false, false)).toBeNull();
  });

  it('plans an upload as files and the bundle, never an archive, and applies that digest', async () => {
    const sent: unknown[] = [];
    const { user } = setup({
      'POST /api/admin/config/plans': (request) => {
        sent.push(request.body);
        return plan();
      },
      'POST /api/admin/config/applies': (request) => {
        sent.push(request.body);
        return jsonApi(201, {
          data: applyRow('applied'),
          meta: { outcome: 'applied', seed: { created: 2, recorded: 0 } },
        });
      },
    });
    await user.upload(await screen.findByTestId('packages-file'), await bundleFile());
    await user.click(screen.getByTestId('packages-plan-button'));
    expect(await screen.findByTestId('packages-conflicts')).toHaveTextContent('contacts');
    expect(screen.getByTestId('packages-steps')).toHaveTextContent('accounts');
    const planned = sent[0] as { data: { attributes: { files: { path: string }[]; bundle: { seed: unknown[] } } } };
    expect(planned.data.attributes.files.map((f) => f.path)).toEqual([
      'collections/k~accounts.json',
      'config-tree.json',
    ]);
    expect(planned.data.attributes.bundle.seed).toHaveLength(1);
    await user.click(screen.getByTestId('packages-apply'));
    expect(await screen.findByTestId('packages-result')).toHaveTextContent('Applied');
    expect((sent[1] as { data: { attributes: { planDigest: string } } }).data.attributes.planDigest).toBe(DIGEST);
  });

  it('a destructive plan needs the tick, and the seed checkbox leaves the seeds out', async () => {
    const sent: { data: { attributes: { bundle: { seed: unknown[] } } } }[] = [];
    const { user } = setup({
      'POST /api/admin/config/plans': (request) => {
        sent.push(request.body as (typeof sent)[number]);
        return plan({ destructive: true, steps: [step('delete', 'old', true)] });
      },
    });
    await user.upload(await screen.findByTestId('packages-file'), await bundleFile());
    await user.click(screen.getByTestId('packages-seed'));
    await user.click(screen.getByTestId('packages-plan-button'));
    expect(await screen.findByTestId('packages-destructive')).toHaveTextContent('old');
    expect(sent[0]?.data.attributes.bundle.seed).toEqual([]);
    expect(screen.getByTestId('packages-apply')).toBeDisabled();
    await user.click(screen.getByTestId('packages-destructive-tick'));
    expect(screen.getByTestId('packages-apply')).toBeEnabled();
    // A changed seed choice makes the plan stale.
    await user.click(screen.getByTestId('packages-seed'));
    expect(screen.getByTestId('packages-apply')).toBeDisabled();
    expect(screen.getByTestId('packages-apply-block')).toHaveTextContent('stale');
  });

  it('a stale apply stops, and a seed failure shows as an error with the history row', async () => {
    let applies = 0;
    const { user } = setup({
      'POST /api/admin/config/plans': () => plan(),
      'POST /api/admin/config/applies': () => {
        applies += 1;
        return applies === 1
          ? apiError(409, 'PLAN_STALE', 'The target moved since the plan')
          : jsonApi(201, {
              data: applyRow('partial'),
              meta: { outcome: 'seed-failed' },
            });
      },
      'GET /api/admin/config/applies': () => list([applyRow('partial')], '/api/admin/config/applies'),
    });
    await user.upload(await screen.findByTestId('packages-file'), await bundleFile());
    await user.click(screen.getByTestId('packages-plan-button'));
    await user.click(await screen.findByTestId('packages-apply'));
    expect(await screen.findByTestId('packages-result-error')).toHaveTextContent('moved');
    expect(screen.getByTestId('packages-apply')).toBeDisabled();
    await user.click(screen.getByTestId('packages-plan-button'));
    await user.click(await screen.findByTestId('packages-apply'));
    expect(await screen.findByTestId('packages-result-error')).toHaveTextContent('seed records failed');
    await waitFor(() => expect(screen.getByTestId('packages-history')).toHaveTextContent('partial'));
  });

  // kn-dev spec p2/36 R28 (Craig 2026-11-23): a busy plan or apply is sent again in a bounded window.
  const busy = (code = 'SCHEMA_BUSY') =>
    jsonApi(503, { errors: [{ status: '503', code, detail: 'The tenant is busy' }] }, { 'Retry-After': '0' });

  it('a busy apply with Retry-After is sent again and applies', async () => {
    let applies = 0;
    const { user } = setup({
      'POST /api/admin/config/plans': () => plan({ destructive: true, steps: [step('delete', 'old', true)] }),
      'POST /api/admin/config/applies': () => {
        applies += 1;
        return applies === 1
          ? busy('DATABASE_BUSY')
          : jsonApi(201, { data: applyRow('applied'), meta: { outcome: 'applied' } });
      },
    });
    await user.upload(await screen.findByTestId('packages-file'), await bundleFile());
    await user.click(screen.getByTestId('packages-plan-button'));
    await user.click(await screen.findByTestId('packages-destructive-tick'));
    await user.click(screen.getByTestId('packages-apply'));
    expect(await screen.findByTestId('packages-result')).toHaveTextContent('Applied');
    expect(applies).toBe(2);
    expect(screen.queryByTestId('packages-result-error')).not.toBeInTheDocument();
  });

  it('a plan or apply still busy after the window shows the error', async () => {
    let plans = 0;
    let applies = 0;
    const { user } = setup({
      'POST /api/admin/config/plans': () => {
        plans += 1;
        return plans === 1 ? busy() : plan();
      },
      'POST /api/admin/config/applies': () => {
        applies += 1;
        return busy();
      },
    });
    await user.upload(await screen.findByTestId('packages-file'), await bundleFile());
    await user.click(screen.getByTestId('packages-plan-button'));
    await user.click(await screen.findByTestId('packages-apply'));
    expect(await screen.findByTestId('packages-result-error')).toHaveTextContent('The tenant is busy');
    expect(plans).toBe(2);
    expect(applies).toBe(1 + MAX_READ_RETRIES);
  });

  it('retryBusy retries only a 503 with Retry-After, at most MAX_READ_RETRIES times', async () => {
    const answered = (status: number, retryAfterMs: number | null) =>
      new ApiError({ kind: 'http', status, retryAfterMs, errors: [{ status: String(status), code: 'X' }] });
    const waits: number[] = [];
    const sleep = async (ms: number) => {
      waits.push(ms);
    };
    let sends = 0;
    await expect(
      retryBusy(async () => {
        sends += 1;
        if (sends < 3) throw answered(503, 60_000);
        return 'ok';
      }, sleep),
    ).resolves.toBe('ok');
    expect(waits).toEqual([MAX_RETRY_WAIT_MS, MAX_RETRY_WAIT_MS]);

    for (const error of [answered(503, null), answered(409, 1000), new Error('x')]) {
      sends = 0;
      await expect(
        retryBusy(async () => {
          sends += 1;
          throw error;
        }, sleep),
      ).rejects.toBe(error);
      expect(sends).toBe(1);
    }

    sends = 0;
    await expect(
      retryBusy(async () => {
        sends += 1;
        throw answered(503, 0);
      }, sleep),
    ).rejects.toBeInstanceOf(ApiError);
    expect(sends).toBe(1 + MAX_READ_RETRIES);
  });

  it('reads the history without a sort, which core does not support', async () => {
    const queries: URLSearchParams[] = [];
    setup({
      'GET /api/admin/config/applies': (request) => {
        queries.push(request.query);
        return list([applyRow('applied')], '/api/admin/config/applies');
      },
    });
    expect(await screen.findByTestId('packages-history')).toHaveTextContent('applied');
    expect(queries.length).toBeGreaterThan(0);
    for (const query of queries) expect(query.has('sort')).toBe(false);
  });

  it('exports a sealed bundle with no seeds', async () => {
    const urls: Blob[] = [];
    URL.createObjectURL = (blob: Blob) => {
      urls.push(blob);
      return 'blob:x';
    };
    URL.revokeObjectURL = () => {};
    const { user } = setup({
      'POST /api/admin/config/exports': () =>
        jsonApi(200, { data: { type: 'config-exports', id: 'e', attributes: { files: TREE } } }),
    });
    await user.type(await screen.findByTestId('packages-export-name'), 'crm');
    await user.click(screen.getByTestId('packages-export'));
    await waitFor(() => expect(urls).toHaveLength(1));
  });
});

/** core's packages row (kn-dev spec p2/36 R23): a setup view of the one `kn.packages` block. */
const PACKAGES_ROUTE: UiRouteRow = {
  id: 'route-packages',
  name: 'core.packages',
  path: '/setup/packages',
  title: 'Packages',
  description: null,
  icon: null,
  area: 'setup',
  chrome: 'setup',
  target: { kind: 'view', ref: 'core.packages' },
  permissions: [],
  setupCategory: null,
  enabled: true,
  sortOrder: 0,
};

const PACKAGES_VIEW = {
  schemaVersion: 1,
  state: {},
  sources: {},
  actions: {},
  nodes: [
    {
      kind: 'component',
      id: 'packages',
      type: 'kn.packages',
      componentVersion: '1.0.0',
      props: {},
      slots: {},
      events: {},
    },
  ],
};

describe('the packages page on its setup route (kn-dev spec p2/41 R28)', () => {
  const renders = (requests: readonly ApiRequest[]) =>
    requests.filter((request) => request.path.endsWith('/render')).length;

  async function appliedWithError(api: Readonly<Record<string, (request: ApiRequest) => Response>> = {}) {
    const watches = liveWatches();
    const harness = renderSetup('/setup/packages', {
      rows: [...SEED_ROUTES, PACKAGES_ROUTE],
      wrap: watches.wrap,
      api: {
        'GET /api/ui-views/core.packages/render': () => viewRender('core.packages', 'setup', PACKAGES_VIEW),
        'GET /api/admin/config/applies': () => list([], '/api/admin/config/applies'),
        'POST /api/admin/config/plans': () => plan(),
        'POST /api/admin/config/applies': () =>
          jsonApi(201, { data: applyRow('partial'), meta: { outcome: 'seed-failed' } }),
        ...api,
      },
    });
    const { user } = harness;
    await user.upload(await screen.findByTestId('packages-file'), await bundleFile());
    await user.click(screen.getByTestId('packages-plan-button'));
    await user.click(await screen.findByTestId('packages-apply'));
    const banner = await screen.findByTestId('packages-result-error');
    expect(watches.watched()).toEqual(['core.chrome.setup', 'core.packages']);
    return { ...harness, watches, banner };
  }

  it('a resync keeps the page: the apply result stays while the views re-admit', async () => {
    const { watches, banner, requests } = await appliedWithError();
    const before = renders(requests);

    // A replica that reloaded its consumers ends every watch with `resync` (kn-core's hub).
    act(() => watches.close('resync'));

    await waitFor(() => expect(renders(requests)).toBe(before + 2));
    await waitFor(() => expect(watches.watched()).toEqual(['core.chrome.setup', 'core.packages']));
    expect(screen.getByTestId('packages-result-error')).toBe(banner);
    expect(banner).toHaveTextContent('seed records failed');
  });

  it('after a resync, a chrome view that answers 404 shows not-found, never the old tree', async () => {
    let chrome: 'ok' | 'gone' = 'ok';
    const { watches, banner } = await appliedWithError({
      'GET /api/ui-views/core.chrome.setup/render': () =>
        chrome === 'ok'
          ? viewRender('core.chrome.setup', 'setup', SETUP_CHROME_DEFINITION)
          : apiError(404, 'VIEW_NOT_FOUND'),
    });
    chrome = 'gone';

    act(() => watches.close('resync'));

    expect(await screen.findByTestId('not-found-page')).toBeInTheDocument();
    expect(banner).not.toBeInTheDocument();
    expect(screen.queryByTestId('setup-frame')).not.toBeInTheDocument();
  });

  it('after a resync, a chrome view that answers 503 keeps the frame and the page until it answers', async () => {
    let chrome: 'ok' | 'busy' = 'ok';
    const chromeReads = { busy: 0, ok: 0 };
    const { watches, banner } = await appliedWithError({
      'GET /api/ui-views/core.chrome.setup/render': () => {
        if (chrome === 'ok') {
          chromeReads.ok += 1;
          return viewRender('core.chrome.setup', 'setup', SETUP_CHROME_DEFINITION);
        }
        chromeReads.busy += 1;
        return apiError(503, 'VIEW_UNAVAILABLE');
      },
    });
    const frame = screen.getByTestId('setup-frame');
    chrome = 'busy';

    act(() => watches.close('resync'));

    // The client's own retries answer 503, then the gate's backoff reads again: nothing unmounts.
    await waitFor(() => expect(chromeReads.busy).toBeGreaterThan(3), { timeout: 8_000 });
    expect(screen.getByTestId('setup-frame')).toBe(frame);
    expect(screen.getByTestId('packages-result-error')).toBe(banner);
    const answered = chromeReads.ok;
    chrome = 'ok';
    await waitFor(() => expect(chromeReads.ok).toBeGreaterThan(answered), { timeout: 8_000 });
    expect(watches.watched()).toEqual(['core.chrome.setup', 'core.packages']);
    expect(screen.getByTestId('setup-frame')).toBe(frame);
    expect(screen.getByTestId('packages-result-error')).toBe(banner);
    expect(screen.queryByTestId('setup-fallback-frame')).not.toBeInTheDocument();
  }, 20_000);

  it('access still unmounts the page at once, and it comes back empty', async () => {
    const { watches, banner } = await appliedWithError();

    // The frame reaches the core in the next microtask (never inside its own call): no timer runs first.
    await act(async () => watches.close('access'));

    expect(banner).not.toBeInTheDocument();
    expect(await screen.findByTestId('packages-page')).toBeInTheDocument();
    expect(screen.queryByTestId('packages-result-error')).not.toBeInTheDocument();
  });
});
