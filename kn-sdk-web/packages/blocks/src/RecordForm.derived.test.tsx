/**
 * The standalone `RecordForm` with derived fields (kn-dev spec p8/16 R20): a derived field the
 * user cannot edit is shown read-only and never sent, so the server derives it; an editable one is
 * an ordinary control whose value is sent. The live preview is the shared core's (kn-ui-core
 * `models::record_form::tests`).
 */
import type { CollectionSchema, CollectionSchemaField } from '@kn/sdk';
import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { RecordForm } from './RecordForm.tsx';
import { createFakeServer } from './testing/fakeServer.ts';
import { FIELD_TYPES, field, resource } from './testing/fixtures.ts';
import { ROUTES } from './testing/harness.tsx';
import { renderBlock } from './testing/render.tsx';

function derived(
  name: string,
  displayName: string,
  derive: NonNullable<CollectionSchemaField['derive']>,
): CollectionSchemaField {
  return field(name, 'DOUBLE', { displayName, derive });
}

const LINES: CollectionSchema = {
  name: 'lines',
  displayName: 'Lines',
  systemCollection: false,
  kind: 'data',
  tenancy: 'tenant',
  readOnly: false,
  displayField: 'name',
  formulaTimeZone: 'UTC',
  fields: [
    field('name', 'STRING'),
    field('quantity', 'DOUBLE'),
    derived('listPrice', 'List price', { expression: '10', editable: true }),
    derived('netTotal', 'Net total', { expression: 'listPrice * quantity' }),
    // A caller who may not read a source is served `{editable}` alone (R18).
    derived('margin', 'Margin', { editable: false }),
  ],
};

const STORED = resource('lines', 'l1', { name: 'Widget', quantity: 3, listPrice: 10, netTotal: 30, margin: 4 });

function server() {
  return createFakeServer({ collections: [{ schema: LINES, records: [STORED] }], fieldTypes: FIELD_TYPES });
}

function writes(rendered: ReturnType<typeof renderBlock>, method: string) {
  return rendered.server.requests.filter((request) => request.method === method);
}

describe('RecordForm derived fields', () => {
  it('a non-editable derived field is read-only and left out of a create', async () => {
    const user = userEvent.setup();
    const rendered = renderBlock(<RecordForm collection="lines" routes={ROUTES} />, { server: server() });
    const fields = await screen.findByTestId('form-fields');
    expect(screen.queryByTestId('field-netTotal')).toBeNull();
    expect(screen.queryByTestId('field-margin')).toBeNull();
    expect(within(fields).getByTestId('field-netTotal-value')).toHaveTextContent('Net total');
    expect(within(fields).getByTestId('field-margin-value')).toBeInTheDocument();

    await user.type(screen.getByTestId('field-name'), 'Gadget');
    await user.type(screen.getByTestId('field-quantity'), '2');
    await user.type(screen.getByTestId('field-listPrice'), '7');
    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(writes(rendered, 'POST')).toHaveLength(1));
    expect(writes(rendered, 'POST')[0]?.body).toEqual({
      data: { type: 'lines', attributes: { name: 'Gadget', quantity: 2, listPrice: 7 } },
    });
  });

  it('an edit shows the stored derived value and does not send it', async () => {
    const user = userEvent.setup();
    const rendered = renderBlock(<RecordForm collection="lines" id="l1" routes={ROUTES} />, { server: server() });
    expect(await screen.findByTestId('field-netTotal-value')).toHaveTextContent('30');
    expect(screen.getByTestId('field-listPrice')).toHaveValue(10);

    await user.clear(screen.getByTestId('field-quantity'));
    await user.type(screen.getByTestId('field-quantity'), '4');
    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(writes(rendered, 'PATCH')).toHaveLength(1));
    expect(writes(rendered, 'PATCH')[0]?.body).toEqual({
      data: { type: 'lines', id: 'l1', attributes: { quantity: 4 } },
    });
  });
});
