// kn-dev spec p8/33 R12, R14: New view offers Blank (preselected) and the active view templates;
// a template asks for a collection, says what its fill leaves out, and creates the filled view.
import { screen, waitFor } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { type ApiHandler, apiError, jsonApi, list } from '../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../testing.tsx';
import { NewView } from './NewView.tsx';

const PROPS = { editRoute: 'core.views.edit', collectionRoute: 'core.collections.detail' };
const ID = '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a';

/** The attributes a recorded write sent. */
const attributesOf = (request: { readonly body: unknown } | undefined): Record<string, unknown> => {
  const body = request?.body as { readonly data?: { readonly attributes?: Record<string, unknown> } } | undefined;
  return body?.data?.attributes ?? {};
};

const SCHEMA = {
  name: 'orders',
  displayName: 'Orders',
  systemCollection: false,
  readOnly: false,
  displayField: 'subject',
  kind: 'data',
  tenancy: 'tenant',
  fields: [{ name: 'subject', displayName: 'Subject', type: 'STRING', required: true }],
};

/** A table over the collection, with a stage path only when it has a stage field. */
const TEMPLATE = {
  type: 'ui-view-templates',
  id: 't1',
  attributes: {
    name: 'tenant.table',
    label: 'One table',
    description: 'A table of the records',
    kind: 'view',
    sortOrder: 1,
    active: true,
    definition: {
      schemaVersion: 1,
      state: {},
      sources: {},
      actions: {},
      nodes: [
        {
          kind: 'component',
          id: 'records',
          type: 'kn.record-list',
          componentVersion: '1.7.0',
          props: { collection: { $fill: 'collection' }, columns: { $fill: 'listColumns' } },
          slots: {},
          events: {},
        },
        {
          when: 'stageField',
          kind: 'component',
          id: 'stage',
          type: 'kn.stage-path',
          componentVersion: '1.0.0',
          props: { field: { $fill: 'stageField' } },
          slots: {},
          events: {},
        },
      ],
    },
  },
};

function api(overrides: Record<string, ApiHandler> = {}): Record<string, ApiHandler> {
  return {
    'GET /api/ui-view-templates': () => list([TEMPLATE], '/api/ui-view-templates'),
    'GET /api/collections': () =>
      list(
        [{ type: 'collections', id: ID, attributes: { name: 'orders', displayName: 'Orders' } }],
        '/api/collections',
      ),
    'GET /api/collection-definitions/orders': () =>
      jsonApi(200, { data: { type: 'collection-definitions', id: 'orders', attributes: SCHEMA } }),
    'POST /api/ui-views': (request) =>
      jsonApi(201, { data: { ...(request.body as { data: object }).data, id: 'v-new' } }),
    ...overrides,
  };
}

const names = async (user: ReturnType<typeof renderBlock>['user']) => {
  await user.type(screen.getByLabelText(/Display name/), 'Queue');
  await user.type(screen.getByLabelText(/^Name/), 'tenant.queue');
};

const pickOrders = async (user: ReturnType<typeof renderBlock>['user']) => {
  await user.click(await screen.findByTestId('template-tenant.table'));
  await screen.findByRole('option', { name: 'Orders' });
  await user.selectOptions(screen.getByTestId('view-new-collection'), 'orders');
};

describe('kn.view-new', () => {
  it('starts blank by default', async () => {
    const { router, requests, user } = renderBlock(NewView, PROPS, { api: api() });
    expect(await screen.findByTestId('template-builtin')).toBeChecked();
    await names(user);
    await user.click(screen.getByRole('button', { name: 'Create' }));
    await waitFor(() => expect(router.state.location.pathname).toBe('/views/tenant.queue/edit'));
    const attributes = attributesOf(requests.find((request) => request.method === 'POST'));
    expect(attributes.definition).toMatchObject({ nodes: [] });
  });

  it('fills a template for the picked collection and says what it leaves out', async () => {
    const { router, requests, user } = renderBlock(NewView, PROPS, { api: api() });
    await names(user);
    await pickOrders(user);
    expect(await screen.findByTestId('template-omissions')).toHaveTextContent(/stage/i);
    expect(screen.getByRole('link')).toHaveAttribute('href', expect.stringContaining(ID));
    await user.click(screen.getByRole('button', { name: 'Create' }));
    await waitFor(() => expect(router.state.location.pathname).toBe('/views/tenant.queue/edit'));
    const definition = JSON.stringify(attributesOf(requests.find((request) => request.method === 'POST')).definition);
    expect(definition).toContain('"collection":"orders"');
    expect(definition).not.toContain('kn.stage-path');
    expect(definition).not.toContain('$fill');
  });

  it('shows the server diagnostic when a create fails', async () => {
    const { user } = renderBlock(NewView, PROPS, {
      api: api({ 'POST /api/ui-views': () => apiError(422, 'VIEW_INVALID', 'No renderer draws this block') }),
    });
    await names(user);
    await pickOrders(user);
    await user.click(screen.getByRole('button', { name: 'Create' }));
    expect(await screen.findByText('No renderer draws this block')).toBeVisible();
  });

  it('keeps Blank when the templates cannot be read', async () => {
    renderBlock(NewView, PROPS, {
      api: api({ 'GET /api/ui-view-templates': () => apiError(403, 'FORBIDDEN') }),
    });
    expect(await screen.findByRole('button', { name: 'Create' })).toBeVisible();
    expect(screen.queryByTestId('template-builtin')).toBeNull();
  });
});
