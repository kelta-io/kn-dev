// `kn.config-editor`'s item header (kn-dev spec p5/08 C26): the read-only fields the form never
// holds, and the record actions a view names, each hidden by its own `visible`.
import type { RecordAction } from '@kn/blocks';
import { screen } from '@testing-library/react';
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
