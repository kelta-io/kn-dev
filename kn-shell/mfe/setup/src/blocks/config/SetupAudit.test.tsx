import { screen, waitFor, within } from '@testing-library/react';
import { expect, it } from 'vitest';
import seed from '../../../../../../kn-core/metadata/system/records/ui-views.json';
import { list, SEED_ROUTES, viewRender } from '../../../../../src/testing/shell.tsx';
import { renderSetup } from '../../testing.tsx';

it('renders the packaged columns and applies a filter using the API field name', async () => {
  const definition = seed.records.find((row) => row.name === 'core.setup-audit')?.definition;
  const attributes = {
    changedAt: '2026-01-01T00:00:00Z',
    operation: 'update',
    configType: 'example',
    recordId: 'sample',
    version: '2',
    actorId: null,
    source: 'system',
    changedFields: ['label'],
  };
  const path = '/setup-audit';
  const { user, requests } = renderSetup(path, {
    rows: SEED_ROUTES.map((row) =>
      row.path === '/views/:name/edit'
        ? { ...row, path, target: { kind: 'view', ref: 'core.setup-audit', params: {} } }
        : row,
    ),
    api: {
      'GET /api/ui-views/core.setup-audit/render': () => viewRender('core.setup-audit', 'setup', definition),
      'GET /api/admin/config/types': () =>
        list([{ type: 'config-types', id: 'example', attributes: { name: 'example' } }], '/api/admin/config/types'),
      'GET /api/admin/config/audit': () =>
        list([{ type: 'config-audit', id: 'one', attributes }], '/api/admin/config/audit'),
    },
  });
  const table = await screen.findByRole('table');
  // Each column is a setup block whose code loads lazily on its first draw.
  expect((await within(table).findAllByRole('columnheader')).map((cell) => cell.textContent)).toEqual([
    'Changed at',
    'Change',
    'Type',
    'Item id',
    'Changed by (user id)',
    'Fields',
  ]);
  expect(
    within(table)
      .getAllByRole('cell')
      .map((cell) => cell.textContent),
  ).toEqual([attributes.changedAt, 'update', 'example', 'sample · v2', 'system', 'label']);
  await user.selectOptions(screen.getByRole('combobox', { name: 'Configuration type' }), 'example');
  await user.type(screen.getByRole('textbox', { name: 'Item id' }), 'sample');
  await user.click(screen.getByRole('button', { name: 'Apply' }));
  await waitFor(() =>
    expect(
      Object.fromEntries(requests.filter((r) => r.path === '/api/admin/config/audit').at(-1)?.query ?? []),
    ).toMatchObject({
      'filter[configType][eq]': 'example',
      'filter[recordUUID][eq]': 'sample',
    }),
  );
});
