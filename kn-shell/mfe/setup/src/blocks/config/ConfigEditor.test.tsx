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

// Spec p2/19 R14: unsaved input is guarded. Leaving for another path asks first; a query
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
const pickRecord = (description: string, etag = '"v1"') =>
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
    { etag },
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
  it('asks before leaving unsaved input, stays on Keep editing and leaves on Discard', async () => {
    const { user, router } = renderBlock(ConfigEditor, GUARDED, { api: guarded });
    const field = await screen.findByTestId('field-description');
    expect(screen.queryByTestId('kn-unsaved')).toBeNull();
    await user.clear(field);
    await user.type(field, 'edited');
    expect(field).toHaveValue('edited');

    // A change of query alone is not leaving.
    await act(() => router.navigate('/?sort=name'));
    expect(screen.queryByTestId('kn-unsaved')).toBeNull();
    expect(router.state.location.search).toBe('?sort=name');

    await act(() => router.navigate('/elsewhere'));
    const dialog = await screen.findByTestId('kn-unsaved');
    expect(dialog).toHaveRole('alertdialog');
    await user.click(within(dialog).getByRole('button', { name: 'Keep editing' }));
    await waitFor(() => expect(screen.queryByTestId('kn-unsaved')).toBeNull());
    expect(router.state.location.pathname).toBe('/');
    expect(screen.getByTestId('field-description')).toHaveValue('edited');

    await act(() => router.navigate('/elsewhere'));
    await user.click(within(await screen.findByTestId('kn-unsaved')).getByRole('button', { name: 'Discard' }));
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
    expect(screen.queryByTestId('kn-unsaved')).toBeNull();
  });
});

describe('kn.config-editor and somebody else', () => {
  it('answers a conflict as every editor does, and mine keeps what else they changed', async () => {
    const writes: (string | null)[] = [];
    let version = 1;
    const { user } = renderBlock(ConfigEditor, GUARDED, {
      api: {
        ...guarded,
        [`GET /api/global-picklists/${PICK}`]: () => pickRecord(version === 1 ? 'first' : 'theirs', `"v${version}"`),
        [`PATCH /api/global-picklists/${PICK}`]: (request) => {
          const match = request.ifMatch;
          writes.push(match);
          if (match === '"v2"') return pickRecord('mine', '"v3"');
          version = 2;
          return jsonApi(409, { errors: [{ status: '409', code: 'STALE_WRITE', title: 'Stale' }] });
        },
      },
    });
    const field = await screen.findByTestId('field-description');
    await user.clear(field);
    await user.type(field, 'mine');
    await user.click(screen.getByTestId('save-button'));
    const dialog = await screen.findByTestId('kn-edit-conflict');
    // A form has no undo, so the dialog says that theirs loses mine.
    expect(dialog).toHaveTextContent('lost');
    await user.click(within(dialog).getByTestId('kn-edit-conflict-mine'));
    await waitFor(() => expect(writes).toEqual(['"v1"', '"v2"']));
  });

  it("a typed credential is never in the tab's storage", async () => {
    const SECRET = 'typed-and-not-saved';
    const { user } = renderBlock(ConfigEditor, GUARDED, { api: guarded });
    const field = await screen.findByTestId('field-description');
    await user.clear(field);
    await user.type(field, SECRET);
    window.dispatchEvent(new Event('beforeunload', { cancelable: true }));
    for (const storage of [sessionStorage, localStorage]) {
      expect(JSON.stringify(Object.entries(storage))).not.toContain(SECRET);
    }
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
