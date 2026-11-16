import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { type ApiHandler, jsonApi, list } from '../../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../../testing.tsx';
import { AdminChanges, adminSets, changeOf, differences } from './AdminChanges.tsx';

const SETS = [{ configType: 'ui-views' }, { configType: 'ui-messages', field: 'area', values: ['setup'] }];
const item = (key: string, attributes: Record<string, unknown>) => ({
  type: 'config-items',
  id: key,
  attributes: { key, provenance: 'core', modified: false, ...attributes },
});
const ITEMS = '/api/admin/config/types/ui-views/items';
const MESSAGES = '/api/admin/config/types/ui-messages/items';

function api(overrides: Record<string, ApiHandler> = {}): Record<string, ApiHandler> {
  return {
    [`GET ${ITEMS}`]: () =>
      list(
        [
          item('core.setup', { modified: true, content: { name: 'core.setup', title: 'Mine' } }),
          item('core.users', { content: { name: 'core.users' } }),
          item('mine', { provenance: 'tenant', modified: true, content: {} }),
        ],
        ITEMS,
      ),
    [`GET ${MESSAGES}`]: () =>
      list(
        [
          item('setup.title', { packageUpdate: true, content: { area: 'setup', value: 'Old' } }),
          item('app.title', { modified: true, content: { area: 'app', value: 'x' } }),
        ],
        MESSAGES,
      ),
    [`GET ${ITEMS}/core.setup/packaged`]: () =>
      jsonApi(200, {
        data: {
          type: 'packaged-config-items',
          id: 'core.setup',
          attributes: { item: { name: 'core.setup', title: 'Setup' } },
        },
      }),
    [`GET ${MESSAGES}/setup.title/packaged`]: () =>
      jsonApi(200, {
        data: {
          type: 'packaged-config-items',
          id: 'setup.title',
          attributes: { item: { area: 'setup', value: 'New' } },
        },
      }),
    ...overrides,
  };
}

describe('kn.admin-changes', () => {
  it('reads the sets and keeps the package rows that differ', () => {
    expect(adminSets([{ configType: 'ui-views' }, { field: 'x' }, 'no'])).toEqual([{ configType: 'ui-views' }]);
    const set = { configType: 'ui-messages', field: 'area', values: ['setup'] };
    expect(changeOf(set, item('a', { modified: true, content: { area: 'setup' } }))?.state).toBe('modified');
    expect(changeOf(set, item('b', { modified: true, content: { area: 'app' } }))).toBeNull();
    expect(changeOf(set, item('c', { provenance: 'tenant', modified: true, content: { area: 'setup' } }))).toBeNull();
    expect(changeOf(set, item('d', { content: { area: 'setup' } }))).toBeNull();
    expect(differences({ a: 1, b: 2 }, { a: 1, b: 3, c: 4 })).toEqual([
      { field: 'b', from: '2', to: '3' },
      { field: 'c', from: '∅', to: '4' },
    ]);
  });

  it('lists each changed row with its difference, and resets one over its difference', async () => {
    const resets: unknown[] = [];
    const { user } = renderBlock(
      AdminChanges,
      { sets: SETS },
      {
        api: api({
          'POST /api/admin/config/item-resets': (request) => {
            resets.push(request.body);
            return jsonApi(201, { data: { type: 'config-item-resets', id: 'r1', attributes: {} } });
          },
        }),
      },
    );
    const row = await screen.findByTestId('admin-change-ui-views-core.setup');
    expect(screen.getByTestId('admin-change-ui-messages-setup.title')).toHaveTextContent('Package update');
    expect(screen.queryByTestId('admin-change-ui-views-core.users')).toBeNull();
    expect(screen.queryByTestId('admin-change-ui-views-mine')).toBeNull();
    expect(screen.queryByTestId('admin-change-ui-messages-app.title')).toBeNull();
    await waitFor(() => expect(row).toHaveTextContent('title: "Mine" → "Setup"'));

    await user.click(within(row).getByTestId('admin-change-reset-ui-views-core.setup'));
    const dialog = await screen.findByRole('alertdialog');
    expect(within(dialog).getByTestId('confirm-dialog-target')).toHaveTextContent('ui-views core.setup');
    await waitFor(() => expect(dialog).toHaveTextContent('title: "Mine" → "Setup"'));
    await user.click(within(dialog).getByTestId('confirm-dialog-confirm'));
    await waitFor(() =>
      expect(resets).toEqual([
        { data: { type: 'config-item-resets', attributes: { configType: 'ui-views', key: 'core.setup' } } },
      ]),
    );
  });

  it('Reset all resets the admin UI after confirmation', async () => {
    const resets: unknown[] = [];
    const { user } = renderBlock(
      AdminChanges,
      { sets: SETS },
      {
        api: api({
          'POST /api/admin/config/item-resets': (request) => {
            resets.push(request.body);
            return jsonApi(201, { data: { type: 'config-item-resets', id: 'r1', attributes: {} } });
          },
        }),
      },
    );
    await screen.findByTestId('admin-changes-list');
    await user.click(screen.getByTestId('admin-changes-reset-all'));
    const dialog = await screen.findByRole('alertdialog');
    expect(within(dialog).getByTestId('confirm-dialog-target')).toHaveTextContent(
      'ui-views core.setup, ui-messages setup.title',
    );
    expect(resets).toEqual([]);
    await user.click(within(dialog).getByTestId('confirm-dialog-confirm'));
    await waitFor(() =>
      expect(resets).toEqual([{ data: { type: 'config-item-resets', attributes: { scope: 'admin-ui' } } }]),
    );
  });

  it('says so when nothing differs, and Reset all is disabled', async () => {
    renderBlock(
      AdminChanges,
      { sets: [{ configType: 'ui-views' }] },
      { api: { [`GET ${ITEMS}`]: () => list([item('core.users', { content: {} })], ITEMS) } },
    );
    expect(await screen.findByTestId('admin-changes-empty')).toBeVisible();
    expect(screen.getByTestId('admin-changes-reset-all')).toBeDisabled();
  });
});
