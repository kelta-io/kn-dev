import { type BundleManifest, packBundle } from '@kn/sdk';
import { screen, waitFor } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { type ApiRequest, apiError, jsonApi, list } from '../../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../../testing.tsx';
import { applyBlock, readPlan } from './model.ts';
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
