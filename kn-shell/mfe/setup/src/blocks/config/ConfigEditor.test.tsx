// `kn.config-editor`'s item header (kn-dev spec p5/08 C26): the read-only fields the form never
// holds, and the record actions a view names, each hidden by its own `visible`.
import type { RecordAction } from '@kn/blocks';
import { act, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { jsonApi } from '../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../testing.tsx';
import { ConfigEditor } from './ConfigEditor.tsx';

const ID = '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a';
const SCHEMA = {
  name: 'connected-apps',
  displayName: 'Connected apps',
  systemCollection: true,
  readOnly: false,
  displayField: 'name',
  kind: 'config',
  tenancy: 'tenant',
  fields: [
    { name: 'name', displayName: 'Name', type: 'STRING', required: true },
    { name: 'clientId', displayName: 'Client id', type: 'STRING', systemMaintained: true },
    { name: 'principalId', displayName: 'Principal', type: 'STRING', systemMaintained: true },
  ],
};
const api = {
  'GET /api/admin/config/types/connected-apps': () =>
    jsonApi(200, { data: { type: 'config-types', id: 'connected-apps', attributes: { name: 'connected-apps' } } }),
  'GET /api/collection-definitions/connected-apps': () =>
    jsonApi(200, { data: { type: 'collection-definitions', id: 'connected-apps', attributes: SCHEMA } }),
  [`GET /api/connected-apps/${ID}`]: () =>
    jsonApi(200, {
      data: {
        type: 'connected-apps',
        id: ID,
        attributes: { name: 'nightly', clientId: 'kca_01jc0000000000000000000000', principalId: null },
        links: { self: `/acme-co/api/connected-apps/${ID}` },
      },
    }),
};
const PROPS = {
  configType: 'connected-apps',
  id: ID,
  listRoute: 'core.connected-apps',
  recordRoute: 'core.connected-apps.edit',
  readOnlyFields: ['clientId'],
  actions: ['test.shown', 'test.hidden', 'test.missing'],
};

const action = (key: string, visible: boolean, Dialog: RecordAction['Dialog']): RecordAction => ({
  key,
  labelKey: key,
  visible: () => visible,
  Dialog,
});

describe('kn.config-editor item header', () => {
  it('shows the read-only fields and the visible record actions, and opens one', async () => {
    const Dialog = vi.fn(({ record }: { record: { id: string } }) => <p data-testid="opened">{record.id}</p>);
    const { user } = renderBlock(ConfigEditor, PROPS, {
      api,
      recordActions: {
        'test.shown': action('test.shown', true, Dialog),
        'test.hidden': action('test.hidden', false, Dialog),
      },
    });
    expect(await screen.findByTestId('config-field-clientId')).toHaveTextContent('kca_01jc0000000000000000000000');
    expect(screen.queryByTestId('config-field-principalId')).toBeNull();
    expect(screen.getByTestId('record-action-test.shown')).toBeVisible();
    expect(screen.queryByTestId('record-action-test.hidden')).toBeNull();
    expect(screen.queryByTestId('record-action-test.missing')).toBeNull();
    await user.click(screen.getByTestId('record-action-test.shown'));
    expect(await screen.findByTestId('opened')).toHaveTextContent(ID);
  });
});

// Spec p2/19 R14: unsaved input is guarded. Leaving for another path asks Stay or Leave; a query
// change alone, and leaving after a save, never ask.
const PICK = '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f2b';
const PICKLISTS = {
  name: 'global-picklists',
  displayName: 'Global picklists',
  systemCollection: true,
  readOnly: false,
  displayField: 'name',
  kind: 'config',
  tenancy: 'tenant',
  fields: [
    { name: 'name', displayName: 'Name', type: 'STRING', required: true },
    { name: 'description', displayName: 'Description', type: 'STRING' },
  ],
};
const pickRecord = (description: string) =>
  jsonApi(
    200,
    {
      data: {
        type: 'global-picklists',
        id: PICK,
        attributes: { name: 'levels', description },
        links: { self: `/acme-co/api/global-picklists/${PICK}` },
      },
    },
    { etag: '"v1"' },
  );
const guarded = {
  'GET /api/field-types': () =>
    jsonApi(200, { data: [], meta: { page: { total: 0 } }, links: { self: '/acme-co/api/field-types' } }),
  'GET /api/admin/config/types/global-picklists': () =>
    jsonApi(200, { data: { type: 'config-types', id: 'global-picklists', attributes: { name: 'global-picklists' } } }),
  'GET /api/collection-definitions/global-picklists': () =>
    jsonApi(200, { data: { type: 'collection-definitions', id: 'global-picklists', attributes: PICKLISTS } }),
  [`GET /api/global-picklists/${PICK}`]: () => pickRecord('first'),
  [`PATCH /api/global-picklists/${PICK}`]: () => pickRecord('second'),
};
const GUARDED = {
  configType: 'global-picklists',
  id: PICK,
  listRoute: 'core.config',
  recordRoute: 'core.config.record',
};

describe('kn.config-editor unsaved input', () => {
  it('asks before leaving unsaved input, stays on Stay and leaves on Leave', async () => {
    const { user, router } = renderBlock(ConfigEditor, GUARDED, { api: guarded });
    const field = await screen.findByTestId('field-description');
    expect(screen.queryByTestId('config-unsaved-dialog')).toBeNull();
    await user.clear(field);
    await user.type(field, 'edited');
    expect(field).toHaveValue('edited');

    // A change of query alone is not leaving.
    await act(() => router.navigate('/?sort=name'));
    expect(screen.queryByTestId('config-unsaved-dialog')).toBeNull();
    expect(router.state.location.search).toBe('?sort=name');

    await act(() => router.navigate('/elsewhere'));
    const dialog = await screen.findByTestId('config-unsaved-dialog');
    expect(dialog).toHaveRole('alertdialog');
    await user.click(within(dialog).getByRole('button', { name: 'Stay' }));
    await waitFor(() => expect(screen.queryByTestId('config-unsaved-dialog')).toBeNull());
    expect(router.state.location.pathname).toBe('/');
    expect(screen.getByTestId('field-description')).toHaveValue('edited');

    await act(() => router.navigate('/elsewhere'));
    await user.click(await screen.findByTestId('config-unsaved-leave'));
    await waitFor(() => expect(router.state.location.pathname).toBe('/elsewhere'));
  });

  it('leaves without asking once the input is saved', async () => {
    const { user, router } = renderBlock(ConfigEditor, GUARDED, { api: guarded });
    const field = await screen.findByTestId('field-description');
    await user.clear(field);
    await user.type(field, 'second');
    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(screen.getByTestId('save-button')).toBeEnabled());
    await act(() => router.navigate('/elsewhere'));
    expect(router.state.location.pathname).toBe('/elsewhere');
    expect(screen.queryByTestId('config-unsaved-dialog')).toBeNull();
  });
});

describe('kn.config-editor create form', () => {
  const create = {
    configType: 'global-picklists',
    mode: 'new',
    listRoute: 'core.config',
    recordRoute: 'core.config.record',
  };

  it('without newTitle the heading names the collection', async () => {
    renderBlock(ConfigEditor, create, {
      api: {
        ...guarded,
        'GET /api/admin/config/types/global-picklists': () =>
          jsonApi(200, {
            data: {
              type: 'config-types',
              id: 'global-picklists',
              attributes: { name: 'global-picklists', displayName: 'Global picklists' },
            },
          }),
      },
    });
    expect(await screen.findByRole('heading', { level: 1 })).toHaveTextContent('New item in Global picklists');
  });

  it('newTitle is the heading', async () => {
    renderBlock(ConfigEditor, { ...create, newTitle: 'New shared picklist' }, { api: guarded });
    expect(await screen.findByRole('heading', { level: 1 })).toHaveTextContent(/^New shared picklist$/);
  });
});
