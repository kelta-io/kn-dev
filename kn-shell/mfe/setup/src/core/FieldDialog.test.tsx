import type { FieldTypeEntry } from '@kn/sdk/react';
import { screen, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { list, renderWithShell } from '../../../../src/testing/shell.tsx';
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

function renderDialog(props: Partial<FieldDialogProps> = {}) {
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
    { api: { 'GET /api/collections': COLLECTIONS } },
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
