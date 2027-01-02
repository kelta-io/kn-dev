import type { FieldTypeEntry } from '@kn/sdk/react';
import { fireEvent, screen, within } from '@testing-library/react';
import { type ReactNode, useState } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { type ApiHandler, jsonApi, list, renderWithShell } from '../../../../src/testing/shell.tsx';
import { FieldDialog, type FieldDialogProps } from './FieldDialog.tsx';
import { EMPTY_FIELD } from './fields.ts';

const TYPES: ReadonlyMap<string, FieldTypeEntry> = new Map(
  [
    { key: 'STRING', displayName: 'String', renderer: 'text', active: true },
    { key: 'DOUBLE', displayName: 'Number', renderer: 'number', active: true },
    { key: 'LOOKUP', displayName: 'Lookup', renderer: 'reference', active: true },
    { key: 'RETIRED', displayName: 'Retired', renderer: 'text', active: false },
  ].map((type) => [type.key, { ...type, formatter: null, companions: [] }]),
);

const COLLECTIONS = () =>
  list([
    { type: 'collections', id: 'c1', attributes: { name: 'users', displayName: 'Users' } },
    { type: 'collections', id: 'c2', attributes: { name: 'orders', displayName: 'Orders' } },
  ]);

function renderDialog(props: Partial<FieldDialogProps> = {}, api: Readonly<Record<string, ApiHandler>> = {}) {
  const onSubmit = vi.fn();
  const view = renderWithShell(
    <FieldDialog
      open
      onOpenChange={vi.fn()}
      mode="create"
      initial={EMPTY_FIELD}
      types={TYPES}
      onSubmit={onSubmit}
      {...props}
    />,
    { api: { 'GET /api/collections': COLLECTIONS, ...api } },
  );
  return { ...view, onSubmit, dialog: screen.getByRole('dialog') };
}

describe('field dialog', () => {
  it('Type lists the active field types: keys as values, display names as labels', () => {
    const { dialog } = renderDialog();
    const options = [...within(dialog).getByLabelText('Type').querySelectorAll('option')]
      .filter((option) => option.value !== '')
      .map((option) => [option.value, option.textContent]);
    expect(options).toEqual([
      ['LOOKUP', 'Lookup'],
      ['DOUBLE', 'Number'],
      ['STRING', 'String'],
    ]);
  });

  it('adds a field with name, display name, type and required', async () => {
    const { user, dialog, onSubmit } = renderDialog();
    expect(within(dialog).getByRole('heading', { name: 'Add field' })).toBeVisible();
    await user.type(within(dialog).getByLabelText('Name', { exact: true }), 'amount');
    await user.type(within(dialog).getByLabelText('Display name'), 'Amount');
    await user.selectOptions(within(dialog).getByLabelText('Type'), 'DOUBLE');
    await user.click(within(dialog).getByRole('checkbox', { name: 'Required' }));
    await user.click(within(dialog).getByRole('button', { name: 'Add field' }));
    expect(onSubmit).toHaveBeenCalledWith({
      name: 'amount',
      displayName: 'Amount',
      type: 'DOUBLE',
      required: true,
      referenceTarget: '',
    });
  });

  // kn-dev spec p8/43 R24–R26.
  it("a new field's name follows its display name until it is typed", async () => {
    const { user, dialog } = renderDialog();
    expect(within(dialog).getAllByRole('textbox')[0]).toBe(within(dialog).getByLabelText('Display name'));
    const name = within(dialog).getByLabelText('Name', { exact: true });
    await user.type(within(dialog).getByLabelText('Display name'), 'Follow-up date');
    expect(name).toHaveValue('follow_up_date');
    await user.clear(name);
    await user.type(name, 'deadline');
    await user.type(within(dialog).getByLabelText('Display name'), ' at last');
    expect(name).toHaveValue('deadline');
  });

  it("a stored field's name never follows", async () => {
    const { user, dialog } = renderDialog({
      mode: 'edit',
      initial: { ...EMPTY_FIELD, name: 'amount', displayName: 'Amount', type: 'DOUBLE' },
    });
    await user.type(within(dialog).getByLabelText('Display name'), ' due');
    expect(within(dialog).getByLabelText('Name', { exact: true })).toHaveValue('amount');
  });

  it("a refusal moves focus to the first field with an error, its own or the server's", async () => {
    // A caller whose server refuses the name.
    function Refused(): ReactNode {
      const [errors, setErrors] = useState<FieldDialogProps['errors']>();
      const refuse = () => setErrors({ name: 'Another field already has this name.' });
      return (
        <FieldDialog
          open
          onOpenChange={vi.fn()}
          mode="create"
          initial={EMPTY_FIELD}
          types={TYPES}
          onSubmit={refuse}
          errors={errors}
        />
      );
    }
    const { user } = renderWithShell(<Refused />, { api: { 'GET /api/collections': COLLECTIONS } });
    const dialog = screen.getByRole('dialog');
    const add = within(dialog).getByRole('button', { name: 'Add field' });
    await user.click(add);
    expect(within(dialog).getByLabelText('Display name')).toHaveFocus();
    await user.type(within(dialog).getByLabelText('Display name'), 'Amount');
    await user.click(add);
    expect(within(dialog).getByLabelText('Type')).toHaveFocus();
    await user.selectOptions(within(dialog).getByLabelText('Type'), 'STRING');
    await user.click(add);
    expect(within(dialog).getByLabelText('Name', { exact: true })).toHaveFocus();
  });

  it('a reference type asks for its target collection', async () => {
    const { user, dialog, onSubmit } = renderDialog();
    expect(within(dialog).queryByLabelText('Target collection')).toBeNull();
    await user.type(within(dialog).getByLabelText('Name', { exact: true }), 'owner');
    await user.type(within(dialog).getByLabelText('Display name'), 'Owner');
    await user.selectOptions(within(dialog).getByLabelText('Type'), 'LOOKUP');
    await user.click(within(dialog).getByRole('button', { name: 'Add field' }));
    expect(onSubmit).not.toHaveBeenCalled();
    const target = within(dialog).getByLabelText('Target collection');
    expect(target).toHaveAccessibleDescription('This is required.');
    await within(dialog).findByRole('option', { name: 'Users' });
    await user.selectOptions(target, 'users');
    await user.click(within(dialog).getByRole('button', { name: 'Add field' }));
    expect(onSubmit).toHaveBeenCalledWith(expect.objectContaining({ type: 'LOOKUP', referenceTarget: 'users' }));
  });

  it('refuses a name that breaks the pattern, and an empty display name', async () => {
    const { user, dialog, onSubmit } = renderDialog();
    await user.type(within(dialog).getByLabelText('Name', { exact: true }), '1st field');
    await user.selectOptions(within(dialog).getByLabelText('Type'), 'STRING');
    await user.click(within(dialog).getByRole('button', { name: 'Add field' }));
    expect(onSubmit).not.toHaveBeenCalled();
    expect(within(dialog).getByLabelText('Name', { exact: true })).toHaveAccessibleDescription(
      'Use letters, digits and _, starting with a letter.',
    );
    expect(within(dialog).getByLabelText('Display name')).toHaveAccessibleDescription('This is required.');
  });

  it('editing locks name, type and target, and saves', async () => {
    const { user, dialog, onSubmit } = renderDialog({
      mode: 'edit',
      initial: { name: 'owner', displayName: 'Owner', type: 'LOOKUP', required: false, referenceTarget: 'users' },
    });
    expect(within(dialog).getByRole('heading', { name: 'Edit field' })).toBeVisible();
    expect(within(dialog).getByLabelText('Name', { exact: true })).toBeDisabled();
    expect(within(dialog).getByLabelText('Type')).toBeDisabled();
    expect(within(dialog).getByLabelText('Target collection')).toBeDisabled();
    expect(within(dialog).getAllByText('Cannot change after creation')).toHaveLength(3);
    await user.clear(within(dialog).getByLabelText('Display name'));
    await user.type(within(dialog).getByLabelText('Display name'), 'Account owner');
    await user.click(within(dialog).getByRole('button', { name: 'Save' }));
    expect(onSubmit).toHaveBeenCalledWith(expect.objectContaining({ name: 'owner', displayName: 'Account owner' }));
  });

  it('shows the caller errors at their inputs and the rest in a summary', () => {
    const { dialog } = renderDialog({ errors: { name: 'Name is reserved' }, summary: ['Try later'] });
    expect(within(dialog).getByLabelText('Name', { exact: true })).toHaveAccessibleDescription('Name is reserved');
    expect(within(dialog).getByTestId('error-message')).toHaveTextContent('Try later');
  });
});

it('creates structured picklist options and validates empty or duplicate machine values inline', async () => {
  const types = new Map(TYPES).set('PICKLIST', {
    key: 'PICKLIST',
    displayName: 'Picklist',
    renderer: 'picklist',
    active: true,
    formatter: null,
    companions: [],
  });
  const { user, dialog, onSubmit } = renderDialog({ types });
  await user.type(within(dialog).getByLabelText('Name', { exact: true }), 'state');
  await user.type(within(dialog).getByLabelText('Display name'), 'State');
  await user.selectOptions(within(dialog).getByLabelText('Type'), 'PICKLIST');
  await user.click(within(dialog).getByRole('button', { name: 'Add option' }));
  await user.click(within(dialog).getByRole('button', { name: 'Add field' }));
  expect(onSubmit).not.toHaveBeenCalled();
  expect(within(dialog).getByRole('alert')).toHaveTextContent('unique nonempty values');
  await user.type(within(dialog).getByLabelText('Stored value'), 'open');
  await user.type(within(dialog).getByLabelText('Label', { exact: true }), 'Open');
  await user.click(within(dialog).getByRole('button', { name: 'Add field' }));
  expect(onSubmit).toHaveBeenCalledWith(
    expect.objectContaining({ picklist: { values: [{ value: 'open', label: 'Open' }] } }),
  );
});

const FORMULA_TYPES = new Map(TYPES).set('DERIVED', {
  key: 'DERIVED',
  displayName: 'Formula',
  renderer: 'formula',
  formatter: null,
  companions: [],
  active: true,
});
const NUMBER_TYPE = {
  key: 'DOUBLE',
  displayName: 'Amount',
  renderer: 'number',
  formatter: null,
  companions: [],
  active: true,
  storageType: 'decimal' as const,
};
FORMULA_TYPES.set('DOUBLE', NUMBER_TYPE);

it('edits a prospective wizard formula without creating hidden metadata or checking a missing collection', async () => {
  const { user, dialog, onSubmit, requests } = renderDialog({ types: FORMULA_TYPES });
  await user.type(within(dialog).getByLabelText('Name', { exact: true }), 'Total');
  await user.type(within(dialog).getByLabelText('Display name'), 'Total');
  await user.selectOptions(within(dialog).getByLabelText('Type'), 'DERIVED');
  expect(within(dialog).getByRole('checkbox', { name: 'Required' })).toBeDisabled();
  expect(within(dialog).queryByTestId('formula-samples')).not.toBeInTheDocument();
  await user.click(within(dialog).getByRole('button', { name: 'Add field' }));
  expect(onSubmit).not.toHaveBeenCalled();
  await user.type(within(dialog).getByRole('textbox', { name: /expression/i }), 'Amount + 1');
  await user.selectOptions(within(dialog).getByRole('combobox', { name: /result type/i }), 'NUMBER');
  await user.click(within(dialog).getByRole('button', { name: 'Add field' }));
  expect(onSubmit).toHaveBeenCalledWith(
    expect.objectContaining({ formula: { expression: 'Amount + 1', returnType: 'NUMBER' }, required: false }),
  );
  expect(requests.some((request) => request.method === 'POST')).toBe(false);
});

it('binds existing field checks to collection/field identity and exact explicit samples', async () => {
  const checked = vi.fn(() =>
    jsonApi(201, {
      data: {
        type: 'formula-checks',
        id: 'check',
        attributes: {
          valid: true,
          inferredType: 'NUMBER',
          nullable: false,
          fieldRefs: ['Amount'],
          diagnostics: [],
          environment: { now: '2026-11-03T00:30:00.123Z', tz: 'UTC' },
          engineVersion: '1.0.0',
          tzdbVersion: '2026e',
          limits: { maxExpressionBytes: 65536, maxNesting: 512, maxEvaluationSteps: 1000000, maxOutputBytes: 1048576 },
          preview: { value: '9007199254740994' },
        },
      },
    }),
  );
  const { user, dialog, requests } = renderDialog(
    {
      mode: 'edit',
      collectionId: 'collection-1',
      fieldId: 'field-1',
      types: FORMULA_TYPES,
      fields: [{ ...EMPTY_FIELD, name: 'Amount', type: 'DOUBLE', displayName: 'Amount' }],
      initial: {
        ...EMPTY_FIELD,
        name: 'Total',
        displayName: 'Total',
        type: 'DERIVED',
        formula: { expression: 'Amount + 1', returnType: 'NUMBER' },
      },
    },
    { 'POST /api/formula-checks': checked },
  );
  expect(within(dialog).getByRole('combobox', { name: /result type/i })).toBeDisabled();
  const sample = within(dialog).getByTestId('formula-samples');
  fireEvent.change(sample, { target: { value: '{"Amount":9007199254740993}' } });
  expect(within(dialog).getByRole('button', { name: 'Preview' })).toBeDisabled();
  fireEvent.change(sample, { target: { value: '{"Amount":"9007199254740993"}' } });
  // The editor checks itself after a change (kn-dev spec p8/40 R20).
  await user.type(within(dialog).getByRole('textbox', { name: /expression/i }), ' ');
  await user.keyboard('{Backspace}');
  await within(dialog).findByText('Formula is valid');
  expect(checked).toHaveBeenCalledOnce();
  expect(requests.find((request) => request.path === '/api/formula-checks')?.body).toEqual({
    data: {
      type: 'formula-checks',
      attributes: { expression: 'Amount + 1', returnType: 'NUMBER', values: { Amount: '9007199254740993' } },
      relationships: {
        collectionId: { data: { type: 'collections', id: 'collection-1' } },
        fieldId: { data: { type: 'fields', id: 'field-1' } },
      },
    },
  });
});

it('a stored field takes a BOOLEAN condition; a formula field takes none (kn-dev spec p8/13)', async () => {
  const { user, dialog, onSubmit } = renderDialog({ types: FORMULA_TYPES });
  expect(within(dialog).queryByTestId('field-dialog-condition')).not.toBeInTheDocument();
  await user.type(within(dialog).getByLabelText('Name', { exact: true }), 'reason');
  await user.type(within(dialog).getByLabelText('Display name'), 'Reason');
  await user.selectOptions(within(dialog).getByLabelText('Type'), 'STRING');
  const condition = within(dialog).getByTestId('field-dialog-condition');
  expect(within(condition).getByText('Applies when')).toBeVisible();
  expect(within(condition).getByRole('combobox', { name: /result type/i })).toBeDisabled();
  await user.type(within(condition).getByRole('textbox', { name: /expression/i }), '  status = "LOST" ');
  await user.click(within(dialog).getByRole('button', { name: 'Add field' }));
  expect(onSubmit).toHaveBeenCalledWith(expect.objectContaining({ applicableWhen: 'status = "LOST"' }));

  // Turning the field into a formula drops the condition.
  onSubmit.mockClear();
  await user.selectOptions(within(dialog).getByLabelText('Type'), 'DERIVED');
  expect(within(dialog).queryByTestId('field-dialog-condition')).not.toBeInTheDocument();
  await user.type(within(dialog).getByRole('textbox', { name: /expression/i }), 'Amount + 1');
  await user.selectOptions(within(dialog).getByRole('combobox', { name: /result type/i }), 'NUMBER');
  await user.click(within(dialog).getByRole('button', { name: 'Add field' }));
  expect(onSubmit).toHaveBeenCalledOnce();
  expect(onSubmit.mock.calls[0]?.[0]).not.toHaveProperty('applicableWhen');
});

describe('the Display section (kn-dev spec p8/14 R27)', () => {
  it("sends the type's display and refuses a rule with no condition", async () => {
    const { user, dialog, onSubmit } = renderDialog();
    expect(within(dialog).queryByTestId('field-dialog-display')).toBeNull();
    await user.type(within(dialog).getByLabelText('Name', { exact: true }), 'share');
    await user.type(within(dialog).getByLabelText('Display name'), 'Share');
    await user.selectOptions(within(dialog).getByLabelText('Type'), 'DOUBLE');
    const display = within(dialog).getByTestId('field-dialog-display');
    await user.selectOptions(within(display).getByTestId('field-dialog-display-kind'), 'percent');
    await user.click(within(display).getByTestId('field-dialog-display-add-rule'));
    await user.click(within(dialog).getByRole('button', { name: 'Add field' }));
    expect(onSubmit).not.toHaveBeenCalled();
    expect(within(display).getByRole('alert')).toHaveTextContent('every rule needs a condition');
    await user.click(within(display).getByTestId('field-dialog-display-rule-0-remove'));
    await user.click(within(dialog).getByRole('button', { name: 'Add field' }));
    expect(onSubmit).toHaveBeenCalledWith(
      expect.objectContaining({ type: 'DOUBLE', display: { format: { kind: 'percent' } } }),
    );
  });

  it('drops what a changed type does not take', async () => {
    const { user, dialog, onSubmit } = renderDialog();
    await user.type(within(dialog).getByLabelText('Name', { exact: true }), 'country');
    await user.type(within(dialog).getByLabelText('Display name'), 'Country');
    await user.selectOptions(within(dialog).getByLabelText('Type'), 'DOUBLE');
    await user.selectOptions(within(dialog).getByTestId('field-dialog-display-kind'), 'bytes');
    await user.selectOptions(within(dialog).getByLabelText('Type'), 'STRING');
    expect(within(dialog).queryByTestId('field-dialog-display-kind')).toBeNull();
    await user.click(within(dialog).getByTestId('field-dialog-display-flag'));
    await user.click(within(dialog).getByRole('button', { name: 'Add field' }));
    expect(onSubmit).toHaveBeenCalledWith(expect.objectContaining({ type: 'STRING', display: { valueIcon: 'flag' } }));
  });
});
