// Exercise the packaged nodes, including the registered column and action contracts.
import { screen, within } from '@testing-library/react';
import { expect, it } from 'vitest';
import seed from '../../../../../../kn-core/metadata/system/records/ui-views.json';
import { list, SEED_ROUTES, viewRender } from '../../../../../src/testing/shell.tsx';
import { renderSetup } from '../../testing.tsx';

it('renders the saved column order, values, and actions according to the tenant override policy', async () => {
  const definition = seed.records.find((row) => row.name === 'core.quotas')?.definition;
  const settings = [false, true].map((protectedQuota) => ({
    type: 'effective-settings',
    id: protectedQuota ? 'protected' : 'writable',
    attributes: {
      key: protectedQuota ? 'protected' : 'writable',
      value: 50,
      definition: { quota: {}, allowedScopes: ['tenant'], protected: protectedQuota },
    },
    meta: { usage: { used: 3 } },
  }));
  renderSetup('/quotas', {
    rows: SEED_ROUTES.map((row) =>
      row.path === '/views/:name/edit'
        ? { ...row, path: '/quotas', target: { kind: 'view', ref: 'core.quotas', params: {} } }
        : row,
    ),
    api: {
      'GET /api/ui-views/core.quotas/render': () => viewRender('core.quotas', 'setup', definition),
      'GET /api/admin/settings': () => list(settings, '/api/admin/settings'),
      'GET /api/admin/setting-values': () => list([], '/api/admin/setting-values'),
    },
  });
  const table = await screen.findByRole('table');
  // Each column is a setup block whose code loads lazily on its first draw.
  expect((await within(table).findAllByRole('columnheader')).map((cell) => cell.textContent)).toEqual([
    'Quota',
    'Effective limit',
    'Used',
    'State',
    'From',
    'Actions',
  ]);
  const writable = within(table).getByRole('row', { name: /writable/ });
  expect(
    within(writable)
      .getAllByRole('cell')
      .slice(1, 3)
      .map((cell) => cell.textContent),
  ).toEqual(['50', '3']);
  expect(within(writable).getByRole('button', { name: 'Edit' })).toBeVisible();
  expect(within(table).getByRole('row', { name: /protected/ })).not.toHaveTextContent('Edit');
});
