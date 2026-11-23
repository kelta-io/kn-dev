import { screen, within } from '@testing-library/react';
import { expect, it } from 'vitest';
import { list } from '../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../testing.tsx';
import { SettingsEditor } from './SettingsEditor.tsx';

const api = {
  'GET /api/admin/settings': () =>
    list(
      [
        ['min-length', 'password-policy', 'default'],
        ['max-age', 'password-policy', 'tenant'],
        ['timeout', 'sessions', 'default'],
      ].map(([key, category, scope]) => ({
        type: 'effective-settings',
        id: key,
        attributes: {
          key,
          value: 8,
          source: { scope },
          definition: { category, allowedScopes: ['tenant'], schema: { type: 'integer' } },
        },
      })),
    ),
  'GET /api/admin/setting-values': () => list([]),
};

it('composes the configured columns and filters within the category and keeps inline editing available', async () => {
  const { user } = renderBlock(
    SettingsEditor,
    {
      category: 'password-policy',
      columnLayout: [{ field: 'actions' }, { field: 'setting', label: 'Policy' }],
      filters: [
        { field: 'source', label: 'Scope' },
        { field: 'search', label: 'Find policy' },
      ],
    },
    { api },
  );
  const table = await screen.findByRole('table');
  expect(
    within(table)
      .getAllByRole('columnheader')
      .map((el) => el.textContent),
  ).toEqual(['Actions', 'Policy']);
  const keys = () => screen.queryAllByTestId('setting-row').map((el) => el.dataset.key);
  expect(keys()).toEqual(['min-length', 'max-age']);
  await user.selectOptions(screen.getByRole('combobox', { name: 'Scope' }), 'tenant');
  expect(keys()).toEqual(['max-age']);
  await user.type(screen.getByRole('searchbox', { name: 'Find policy' }), 'min');
  expect(screen.getByTestId('empty-state')).toBeVisible();
  await user.selectOptions(screen.getByRole('combobox', { name: 'Scope' }), '');
  expect(keys()).toEqual(['min-length']);
  await user.click(screen.getByRole('button', { name: 'Edit' }));
  expect(screen.getByTestId('setting-editor')).toBeVisible();
  await user.click(screen.getByRole('button', { name: 'Cancel' }));
  expect(screen.queryByTestId('setting-editor')).toBeNull();
});
