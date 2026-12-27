import { screen, waitFor, within } from '@testing-library/react';
import type { ReactNode } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { type ApiHandler, apiError, jsonApi, list } from '../../../../../../src/testing/shell.tsx';
import { renderPart } from '../../../testing.tsx';
import { CollectionHeader } from './CollectionHeader.tsx';
import { FieldListEditor } from './FieldListEditor.tsx';

const NODE = {
  testId: 'view-node-n',
  nodeId: 'n',
  slotIds: {},
  dispatch: () => undefined,
  slots: {},
  on: {},
  pending: false,
};

const ID = '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a';
const FIELD_TYPES = () =>
  list([
    { type: 'field-types', id: 'STRING', attributes: { key: 'STRING', displayName: 'String', renderer: 'text' } },
    {
      type: 'field-types',
      id: 'DATETIME',
      attributes: { key: 'DATETIME', displayName: 'Date and Time', renderer: 'datetime' },
    },
  ]);
const fieldRow = (id: string, name: string, type: string, extra: Record<string, unknown> = {}) => ({
  type: 'fields',
  id,
  attributes: { name, displayName: name, fieldType: type, required: false, ...extra },
  relationships: { collectionId: { data: { type: 'collections', id: ID } } },
  links: { self: `/acme-co/api/fields/${id}` },
});

/** The seeded collection detail's header and field list, the route's `id` bound, with the rules. */
function SeededDetail({ id }: { readonly id: string }): ReactNode {
  return (
    <>
      <CollectionHeader {...NODE} props={{ id }} />
      <FieldListEditor
        {...NODE}
        props={{
          id,
          rules: true,
          pageRoute: 'core.collections.record-page',
          formRoute: 'core.collections.record-form',
        }}
      />
    </>
  );
}
const renderShell = (path: string, options: Parameters<typeof renderPart>[1] = {}) =>
  renderPart(<SeededDetail id={path.split('/').at(-1) ?? ''} />, options);

function api(overrides: Record<string, ApiHandler> = {}): Record<string, ApiHandler> {
  return {
    'GET /api/field-types': FIELD_TYPES,
    'GET /api/collections': () => list([]),
    [`GET /api/collections/${ID}`]: () =>
      jsonApi(200, {
        data: {
          type: 'collections',
          id: ID,
          attributes: { name: 'orders', displayName: 'Orders', description: 'Customer orders', active: true },
        },
      }),
    'GET /api/fields': () =>
      list([
        fieldRow('f0', 'createdAt', 'DATETIME', { systemMaintained: true }),
        fieldRow('f1', 'title', 'STRING', { required: true }),
        fieldRow('f2', 'note', 'STRING'),
      ]),
    ...overrides,
  };
}

describe('collection detail', () => {
  it('shows the collection and its fields; audit fields are marked System and read-only', async () => {
    const { requests } = renderShell(`/collections/${ID}`, { api: api() });
    expect(await screen.findByTestId('collection-title')).toHaveTextContent('Orders');
    expect(screen.getByTestId('collection-api-name')).toHaveTextContent('orders');
    expect(screen.getByTestId('collection-description')).toHaveTextContent('Customer orders');
    await screen.findByTestId('fields-table');
    const rows = screen.getAllByTestId(/^field-row-/);
    expect(rows.map((row) => row.querySelector('td')?.textContent)).toEqual(['createdAt', 'title', 'note']);
    expect(within(rows[0] as HTMLElement).getByText('System')).toBeVisible();
    await waitFor(() => expect(rows[1]).toHaveTextContent('String'));
    // The edit button's index is the row's index; an audit row has none.
    expect(screen.queryByTestId('edit-field-button-0')).toBeNull();
    expect(screen.getByTestId('edit-field-button-2')).toBeVisible();
    const fields = requests.find((r) => r.path === '/api/fields');
    expect(fields?.query.get('filter[collectionId][eq]')).toBe(ID);
    expect(fields?.query.get('sort')).toBe('fieldOrder');
  });

  it('adds a field with POST /api/fields, its type as fieldType and its collection as a relationship', async () => {
    let created: unknown;
    const { user } = renderShell(`/collections/${ID}`, {
      api: api({
        'POST /api/fields': (request) => {
          created = request.body;
          return jsonApi(201, { data: { type: 'fields', id: 'f3', attributes: {} } });
        },
      }),
    });
    await user.click(await screen.findByTestId('add-field-button'));
    const dialog = await screen.findByTestId('field-dialog');
    await user.type(within(dialog).getByLabelText('Name', { exact: true }), 'amount');
    await user.type(within(dialog).getByLabelText('Display name'), 'Amount');
    await within(dialog).findByRole('option', { name: 'String' });
    await user.selectOptions(within(dialog).getByLabelText('Type'), 'STRING');
    await user.click(within(dialog).getByRole('button', { name: 'Add field' }));
    expect(await screen.findByText('Field saved.')).toBeVisible();
    expect(created).toEqual({
      data: {
        type: 'fields',
        attributes: { name: 'amount', displayName: 'Amount', fieldType: 'STRING', required: false },
        relationships: { collectionId: { data: { type: 'collections', id: ID } } },
      },
    });
  });

  it('a refused field shows the error at its input and keeps the dialog open', async () => {
    const { user } = renderShell(`/collections/${ID}`, {
      api: api({
        'POST /api/fields': () => apiError(400, 'VALIDATION_FAILED', 'Name is reserved', '/data/attributes/name'),
      }),
    });
    await user.click(await screen.findByTestId('add-field-button'));
    const dialog = await screen.findByTestId('field-dialog');
    await user.type(within(dialog).getByLabelText('Name', { exact: true }), 'id');
    await user.type(within(dialog).getByLabelText('Display name'), 'Id');
    await within(dialog).findByRole('option', { name: 'String' });
    await user.selectOptions(within(dialog).getByLabelText('Type'), 'STRING');
    await user.click(within(dialog).getByRole('button', { name: 'Add field' }));
    await waitFor(() =>
      expect(within(dialog).getByLabelText('Name', { exact: true })).toHaveAccessibleDescription('Name is reserved'),
    );
  });

  it('a refused fieldType shows its error at the Type input', async () => {
    const { user } = renderShell(`/collections/${ID}`, {
      api: api({
        'POST /api/fields': () => apiError(400, 'VALIDATION_FAILED', 'Unknown type', '/data/attributes/fieldType'),
      }),
    });
    await user.click(await screen.findByTestId('add-field-button'));
    const dialog = await screen.findByTestId('field-dialog');
    await user.type(within(dialog).getByLabelText('Name', { exact: true }), 'amount');
    await user.type(within(dialog).getByLabelText('Display name'), 'Amount');
    await within(dialog).findByRole('option', { name: 'String' });
    await user.selectOptions(within(dialog).getByLabelText('Type'), 'STRING');
    await user.click(within(dialog).getByRole('button', { name: 'Add field' }));
    await waitFor(() => expect(within(dialog).getByLabelText('Type')).toHaveAccessibleDescription(/Unknown type/));
  });

  it('a delete the server wants confirmed is sent again with confirmDestructive=true', async () => {
    const deletes: string[] = [];
    const { user } = renderShell(`/collections/${ID}`, {
      api: api({
        [`DELETE /api/collections/${ID}`]: (request) => {
          deletes.push(request.query.toString());
          return request.query.get('confirmDestructive') === 'true'
            ? jsonApi(204)
            : jsonApi(409, {
                errors: [{ status: '409', code: 'CONFIRMATION_REQUIRED', detail: 'Records go', meta: { records: 3 } }],
              });
        },
      }),
    });
    await user.click(await screen.findByTestId('delete-button'));
    await user.click(await screen.findByTestId('confirm-dialog-confirm'));
    await screen.findByText('Delete the related records too?');
    await user.click(screen.getByTestId('confirm-dialog-confirm'));
    await waitFor(() => expect(deletes).toEqual(['', 'confirmDestructive=true']));
  });

  it('edits a field with PATCH: display name and required only', async () => {
    let patched: unknown;
    const { user } = renderShell(`/collections/${ID}`, {
      api: api({
        'PATCH /api/fields/f2': (request) => {
          patched = request.body;
          return jsonApi(200, { data: { type: 'fields', id: 'f2', attributes: {} } });
        },
      }),
    });
    await user.click(await screen.findByTestId('edit-field-button-2'));
    const dialog = await screen.findByTestId('field-dialog');
    await user.clear(within(dialog).getByLabelText('Display name'));
    await user.type(within(dialog).getByLabelText('Display name'), 'Notes');
    await user.click(within(dialog).getByRole('button', { name: 'Save' }));
    expect(await screen.findByText('Field saved.')).toBeVisible();
    expect(patched).toEqual({
      data: { type: 'fields', id: 'f2', attributes: { displayName: 'Notes', required: false } },
    });
  });

  it('an unknown collection shows not found in place', async () => {
    renderShell(`/collections/${ID}`, {
      api: api({ [`GET /api/collections/${ID}`]: () => apiError(404, 'NOT_FOUND') }),
    });
    expect(await screen.findByTestId('not-found-page')).toHaveTextContent('Collection not found');
  });
});

it('preserves picklist dependencies and inactive options in a field PATCH', async () => {
  const config = {
    values: [
      { value: 'DE', label: 'Germany' },
      { value: 'old', label: 'Historical', active: false, color: '#808080' },
    ],
    restricted: false,
    dependency: { field: 'region', mapping: { EU: ['DE', 'old'] } },
  };
  let saved: unknown;
  const { user } = renderShell(`/collections/${ID}`, {
    api: api({
      'GET /api/field-types': () =>
        list([
          {
            type: 'field-types',
            id: 'PICKLIST',
            attributes: { key: 'PICKLIST', displayName: 'Picklist', renderer: 'picklist' },
          },
        ]),
      'GET /api/fields': () => list([fieldRow('f2', 'state', 'PICKLIST', { picklist: config })]),
      'PATCH /api/fields/f2': (request) => {
        saved = request.body;
        return jsonApi(200, { data: fieldRow('f2', 'state', 'PICKLIST', { picklist: config }) });
      },
    }),
  });
  await user.click(await screen.findByTestId('edit-field-button-0'));
  const dialog = screen.getByTestId('field-dialog');
  const display = within(dialog).getByLabelText('Display name');
  await user.clear(display);
  await user.type(display, 'Status');
  await user.click(within(dialog).getByRole('button', { name: 'Save' }));
  await waitFor(() =>
    expect(saved).toEqual({
      data: { type: 'fields', id: 'f2', attributes: { displayName: 'Status', required: false, picklist: config } },
    }),
  );
});

it('creates a shared-source picklist through the normal field save flow', async () => {
  let saved: unknown;
  const { user } = renderShell(`/collections/${ID}`, {
    api: api({
      'GET /api/field-types': () =>
        list([
          {
            type: 'field-types',
            id: 'PICKLIST',
            attributes: { key: 'PICKLIST', displayName: 'Picklist', renderer: 'picklist' },
          },
        ]),
      'POST /api/fields': (request) => {
        saved = request.body;
        return jsonApi(201, { data: fieldRow('f3', 'state', 'PICKLIST') });
      },
    }),
  });
  await user.click(await screen.findByTestId('add-field-button'));
  const dialog = screen.getByTestId('field-dialog');
  await user.type(within(dialog).getByLabelText('Name', { exact: true }), 'state');
  await user.type(within(dialog).getByLabelText('Display name'), 'State');
  await within(dialog).findByRole('option', { name: 'Picklist' });
  await user.selectOptions(within(dialog).getByLabelText('Type'), 'PICKLIST');
  await user.selectOptions(within(dialog).getByLabelText('Options source'), 'global');
  await user.type(within(dialog).getByLabelText('Shared list name'), 'ticket_status');
  await user.click(within(dialog).getByRole('button', { name: 'Add field' }));
  await waitFor(() =>
    expect(saved).toEqual({
      data: {
        type: 'fields',
        attributes: {
          name: 'state',
          displayName: 'State',
          fieldType: 'PICKLIST',
          required: false,
          picklist: { global: 'ticket_status' },
        },
        relationships: { collectionId: { data: { type: 'collections', id: ID } } },
      },
    }),
  );
});

const AUTO_NUMBER_TYPES = () =>
  list([
    { type: 'field-types', id: 'STRING', attributes: { key: 'STRING', displayName: 'String', renderer: 'text' } },
    {
      type: 'field-types',
      id: 'AUTO_NUMBER',
      attributes: { key: 'AUTO_NUMBER', displayName: 'Auto Number', renderer: 'text' },
    },
  ]);

describe('collection detail, p2/26 and p2/27', () => {
  it('an auto-number field posts its configuration and is not required', async () => {
    let body: unknown;
    const { user } = renderShell(`/collections/${ID}`, {
      api: api({
        'GET /api/field-types': AUTO_NUMBER_TYPES,
        'POST /api/fields': (request) => {
          body = request.body;
          return jsonApi(201, { data: fieldRow('f9', 'code', 'AUTO_NUMBER') });
        },
      }),
    });
    await user.click(await screen.findByTestId('add-field-button'));
    const dialog = await screen.findByTestId('field-dialog');
    await user.type(within(dialog).getByLabelText('Name', { exact: true }), 'code');
    await user.type(within(dialog).getByLabelText('Display name'), 'Code');
    await within(dialog).findByRole('option', { name: 'Auto Number' });
    await user.selectOptions(within(dialog).getByLabelText('Type'), 'AUTO_NUMBER');
    await user.type(within(dialog).getByLabelText('Prefix'), 'ORD-');
    expect(within(dialog).getByTestId('field-dialog-required')).toBeDisabled();
    await user.click(within(dialog).getByRole('button', { name: 'Add field' }));
    await waitFor(() =>
      expect(body).toMatchObject({
        data: {
          attributes: {
            fieldType: 'AUTO_NUMBER',
            required: false,
            autoNumber: { prefix: 'ORD-', padding: 6, startValue: 1 },
          },
        },
      }),
    );
  });

  it('the rules tab lists a collection rule and shows a refused save at its input', async () => {
    const rule = {
      type: 'validation-rules',
      id: 'r1',
      attributes: { name: 'positive', errorConditionFormula: 'amount < 0', severity: 'ERROR', active: true },
    };
    const { user, requests } = renderShell(`/collections/${ID}`, {
      api: api({
        'GET /api/validation-rules': () => list([rule]),
        'POST /api/validation-rules': () =>
          apiError(422, 'FORMULA_INVALID', 'The rule does not check', '/data/attributes/errorConditionFormula'),
      }),
    });
    await user.click(await screen.findByRole('tab', { name: 'Validation rules' }));
    expect(await screen.findByTestId('rule-row-0')).toHaveTextContent('positive');
    const listed = requests.find((r) => r.path === '/api/validation-rules');
    expect(listed?.query.get('filter[collectionId][eq]')).toBe(ID);
    await user.click(screen.getByTestId('add-rule-button'));
    const dialog = await screen.findByRole('dialog');
    await user.type(within(dialog).getByLabelText(/^Name/), 'other');
    await user.click(within(dialog).getByTestId('rule-dialog-submit'));
    await waitFor(() => expect(within(dialog).getByText('The rule does not check')).toBeVisible());
  });
});

it('sends a field condition only when it changes, a cleared one as null (kn-dev spec p8/13)', async () => {
  const bodies: unknown[] = [];
  const { user } = renderShell(`/collections/${ID}`, {
    api: api({
      'GET /api/fields': () => list([fieldRow('f2', 'reason', 'STRING', { applicableWhen: 'ISBLANK(note)' })]),
      'PATCH /api/fields/f2': (request) => {
        bodies.push(request.body);
        return bodies.length === 1
          ? apiError(400, 'VALIDATION_FAILED', 'Unknown field nope', '/data/attributes/applicableWhen')
          : jsonApi(200, { data: fieldRow('f2', 'reason', 'STRING') });
      },
    }),
  });
  await user.click(await screen.findByTestId('edit-field-button-0'));
  const dialog = screen.getByTestId('field-dialog');
  const condition = within(within(dialog).getByTestId('field-dialog-condition')).getByRole('textbox', {
    name: /expression/i,
  });
  expect(condition).toHaveValue('ISBLANK(note)');
  await user.clear(condition);
  await user.type(condition, 'nope');
  await user.click(within(dialog).getByRole('button', { name: 'Save' }));
  expect(await within(dialog).findByText('Unknown field nope')).toBeVisible();
  expect(bodies[0]).toEqual({
    data: { type: 'fields', id: 'f2', attributes: { displayName: 'reason', required: false, applicableWhen: 'nope' } },
  });
  await user.clear(condition);
  await user.click(within(dialog).getByRole('button', { name: 'Save' }));
  expect(await screen.findByText('Field saved.')).toBeVisible();
  expect(bodies[1]).toEqual({
    data: { type: 'fields', id: 'f2', attributes: { displayName: 'reason', required: false, applicableWhen: null } },
  });
});

describe('the fields workbench (kn-dev spec p8/36 R16-R20)', () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });
  const ordered = () =>
    list([
      fieldRow('f0', 'createdAt', 'DATETIME', { systemMaintained: true, fieldOrder: 0 }),
      fieldRow('f1', 'title', 'STRING', { fieldOrder: 4 }),
      fieldRow('f2', 'note', 'STRING', { fieldOrder: 5 }),
      fieldRow('f3', 'size', 'STRING', { fieldOrder: 9 }),
    ]);
  const names = () => screen.getAllByTestId(/^field-row-/).map((row) => row.querySelector('td')?.textContent);

  it('nothing chosen shows one line of help beside the list', async () => {
    renderShell(`/collections/${ID}`, { api: api() });
    expect(await screen.findByTestId('field-panel-empty')).toHaveTextContent('Choose a field to edit it here');
  });

  it('a server error lands on its input in the panel', async () => {
    const { user } = renderShell(`/collections/${ID}`, {
      api: api({
        'PATCH /api/fields/f1': () => apiError(400, 'VALIDATION_FAILED', 'Too long', '/data/attributes/displayName'),
      }),
    });
    await user.click(await screen.findByTestId('edit-field-button-1'));
    const panel = screen.getByRole('region', { name: 'Edit field' });
    await user.type(within(panel).getByLabelText('Display name'), 'x');
    await user.click(within(panel).getByRole('button', { name: 'Save' }));
    await waitFor(() => expect(within(panel).getByLabelText('Display name')).toHaveAccessibleDescription('Too long'));
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(screen.getByTestId('fields-table')).toBeVisible();
  });

  it('a changed field asks before another one opens, and an unchanged one does not', async () => {
    const { user } = renderShell(`/collections/${ID}`, { api: api() });
    await user.click(await screen.findByTestId('edit-field-button-1'));
    await user.click(screen.getByTestId('edit-field-button-2'));
    expect(screen.queryByRole('alertdialog')).toBeNull();
    const display = () => within(screen.getByTestId('field-dialog')).getByLabelText('Display name');
    expect(display()).toHaveValue('note');
    await user.type(display(), 's');
    await user.click(screen.getByTestId('edit-field-button-1'));
    const question = await screen.findByRole('alertdialog', { name: 'Discard unsaved changes?' });
    await user.click(within(question).getByRole('button', { name: 'Keep editing' }));
    expect(display()).toHaveValue('notes');
    await user.click(screen.getByRole('tab', { name: 'Validation rules' }));
    await user.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: 'Discard' }));
    expect(await screen.findByTestId('add-rule-button')).toBeVisible();
  });

  it('a narrow window opens the form in the dialog', async () => {
    vi.spyOn(window, 'matchMedia').mockImplementation(
      (query) =>
        ({
          media: query,
          matches: query.includes('max-width'),
          addEventListener: () => undefined,
          removeEventListener: () => undefined,
        }) as unknown as MediaQueryList,
    );
    const { user } = renderShell(`/collections/${ID}`, { api: api() });
    await user.click(await screen.findByTestId('edit-field-button-1'));
    expect(await screen.findByRole('dialog', { name: 'Edit field' })).toHaveAttribute('data-testid', 'field-dialog');
    await user.click(screen.getByTestId('field-dialog-cancel'));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
  });

  it('the keyboard moves a field and writes only the numbers that changed', async () => {
    const written: unknown[] = [];
    const patch = (id: string) => (request: { readonly body: unknown }) => {
      written.push(request.body);
      return jsonApi(200, { data: { type: 'fields', id, attributes: {} } });
    };
    const { user } = renderShell(`/collections/${ID}`, {
      api: api({
        'GET /api/fields': ordered,
        'PATCH /api/fields/f2': patch('f2'),
        'PATCH /api/fields/f3': patch('f3'),
      }),
    });
    const handle = await screen.findByRole('button', { name: 'Move size' });
    expect(screen.queryByRole('button', { name: 'Move createdAt' })).toBeNull();
    handle.focus();
    await user.keyboard(' ');
    expect(await screen.findByText('size lifted, position 3 of 3.')).toBeInTheDocument();
    await user.keyboard('{ArrowUp}');
    expect(names()).toEqual(['createdAt', 'title', 'size', 'note']);
    await user.keyboard('{Escape}');
    expect(names()).toEqual(['createdAt', 'title', 'note', 'size']);
    expect(written).toEqual([]);
    await user.keyboard(' {ArrowUp} ');
    await waitFor(() =>
      expect(written).toEqual([
        { data: { type: 'fields', id: 'f3', attributes: { fieldOrder: 5 } } },
        { data: { type: 'fields', id: 'f2', attributes: { fieldOrder: 9 } } },
      ]),
    );
  });

  it('a refused reorder restores the rows', async () => {
    const written: unknown[] = [];
    const { user } = renderShell(`/collections/${ID}`, {
      api: api({
        'GET /api/fields': ordered,
        'PATCH /api/fields/f3': (request) => {
          written.push(request.body);
          return jsonApi(200, { data: { type: 'fields', id: 'f3', attributes: {} } });
        },
        'PATCH /api/fields/f2': () => apiError(403, 'FORBIDDEN', 'You may not change fields'),
      }),
    });
    (await screen.findByRole('button', { name: 'Move size' })).focus();
    await user.keyboard(' {ArrowUp} ');
    expect(await screen.findByText('You may not change fields')).toBeVisible();
    expect(names()).toEqual(['createdAt', 'title', 'note', 'size']);
    // The write before the refused one is put back.
    expect(written).toEqual([
      { data: { type: 'fields', id: 'f3', attributes: { fieldOrder: 5 } } },
      { data: { type: 'fields', id: 'f3', attributes: { fieldOrder: 9 } } },
    ]);
  });

  it('a caller who may not change fields sees no handle', async () => {
    renderShell(`/collections/${ID}`, {
      api: api(),
      objectPermissions: { fields: { canCreate: false, canRead: true, canEdit: false, canDelete: false } },
    } as Parameters<typeof renderPart>[1]);
    await screen.findByTestId('fields-table');
    expect(screen.queryByRole('button', { name: /^Move/ })).toBeNull();
  });

  it('record page and record form are links in the tab row, not tabs', async () => {
    renderShell(`/collections/${ID}`, { api: api() });
    expect(await screen.findByRole('link', { name: 'Record page' })).toBeVisible();
    expect(screen.getByRole('link', { name: 'Record form' })).toBeVisible();
    expect(screen.getAllByRole('tab').map((tab) => tab.textContent)).toEqual(['Fields', 'Validation rules']);
  });
});
