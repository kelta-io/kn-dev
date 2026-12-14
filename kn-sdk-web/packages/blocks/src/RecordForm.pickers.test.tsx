/**
 * Kn-dev spec p8/22: an `enum` string is a select, a by-key string (`x-kn-ref`) a picker over its
 * target that stores the key, and a lookup's starting value shows its record's name. The core
 * decides each; these tests check the DOM and the requests.
 */

import type { CollectionSchema } from '@kn/protocol';
import { screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { type BlocksNavigation, BlocksProvider } from './context.tsx';
import { NO_FILES } from './files.ts';
import { RecordFormNode } from './RecordForm.tsx';
import { component, renderCoreView } from './testing/coreView.tsx';
import type { FakeServerOptions } from './testing/fakeServer.ts';
import { ALL_ALLOWED, FIELD_TYPES, field, id, resource } from './testing/fixtures.ts';
import { FALLBACKS, ROUTES } from './testing/harness.tsx';
import { createViewRegistry, type ViewComponentProps } from './view-runtime/registry.tsx';

const BASE = createViewRegistry();
const REGISTRY = new Map([
  ...BASE,
  [
    'kn.record-form',
    {
      ...(BASE.get('kn.record-form') as NonNullable<ReturnType<typeof BASE.get>>),
      Component: RecordFormNode as (props: ViewComponentProps) => React.ReactNode,
    },
  ],
]);

const NAVIGATION: BlocksNavigation = { href: () => '/', navigate: () => {}, openExternal: () => {} };

const base = { systemCollection: false, kind: 'data', tenancy: 'tenant', readOnly: false } as const;

const PLACES = {
  ...base,
  name: 'places',
  displayName: 'Places',
  displayField: 'name',
  fields: [
    field('name', 'STRING', { required: true }),
    field('kind', 'STRING', { required: true }),
    field('status', 'STRING', { required: true, default: 'ACTIVE', enum: ['ACTIVE', 'SUSPENDED'] }),
    field('parent', 'LOOKUP', {
      reference: { target: 'places', targetField: 'id', relationshipType: 'LOOKUP', relationshipName: null },
    }),
  ],
  schema: {
    type: 'object',
    properties: {
      kind: { type: 'string', 'x-kn-ref': { type: 'kinds', by: 'key', scope: 'tenant', onDelete: 'restrict' } },
    },
  },
} as unknown as CollectionSchema;

const KINDS = {
  ...base,
  name: 'kinds',
  displayName: 'Kinds',
  displayField: 'label',
  fields: [field('code', 'STRING'), field('label', 'STRING')],
  schema: { type: 'object', properties: {}, 'x-kn-natural-key': ['code'] },
} as unknown as CollectionSchema;

const SERVER: FakeServerOptions = {
  collections: [
    { schema: PLACES, records: [resource('places', id(1), { name: 'North' })] },
    {
      schema: KINDS,
      records: [
        resource('kinds', id(11), { code: 'area', label: 'Sales area' }),
        resource('kinds', id(12), { code: 'team', label: 'Team' }),
      ],
    },
  ],
  fieldTypes: FIELD_TYPES,
};

function renderForm(props: Record<string, unknown>) {
  return renderCoreView({
    definition: { nodes: [component('form', 'kn.record-form', { collection: 'places', routes: ROUTES, ...props })] },
    server: SERVER,
    manifest: { routes: [] },
    registry: REGISTRY,
    wrap: (children) => (
      <BlocksProvider navigation={NAVIGATION} permissions={ALL_ALLOWED} fallbacks={FALLBACKS} files={NO_FILES}>
        {children}
      </BlocksProvider>
    ),
  });
}

describe('RecordFormNode pickers', () => {
  it('draws a select for an enum, a picker for a key, and names the starting parent', async () => {
    const user = userEvent.setup();
    const harness = await renderForm({ fieldControls: { parent: { value: id(1) } } });
    const status = await screen.findByTestId('field-status');
    expect(status).toHaveRole('combobox');
    expect(status).toHaveValue('ACTIVE');
    await waitFor(() => expect(screen.getByTestId('field-parent')).toHaveValue('North'));

    await user.type(screen.getByTestId('field-name'), 'East');
    await user.selectOptions(status, 'SUSPENDED');
    await user.click(screen.getByTestId('field-kind'));
    await user.click(await screen.findByRole('option', { name: 'Sales area' }));
    await user.click(screen.getByTestId('save-button'));

    await waitFor(() => expect(harness.server.requests.some((request) => request.method === 'POST')).toBe(true));
    expect(harness.server.requests.find((request) => request.method === 'POST')?.body).toEqual({
      data: {
        type: 'places',
        attributes: { name: 'East', kind: 'area', status: 'SUSPENDED' },
        relationships: { parent: { data: { type: 'places', id: id(1) } } },
      },
    });
  });
});
