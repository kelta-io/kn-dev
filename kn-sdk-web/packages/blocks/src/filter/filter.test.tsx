import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { type ReactNode, useState } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { FilterBuilder } from '../list/FilterBuilder.tsx';
import type { Condition } from '../list/state.ts';
import { dealsServer } from '../testing/harness.tsx';
import { renderBlock } from '../testing/render.tsx';
import { type FilterAsks, FilterEditor, type FilterTestIds } from './FilterEditor.tsx';
import { edited, type FilterEdit, type FilterField, type FilterTree } from './model.ts';

const IDS: FilterTestIds = {
  root: 'editor',
  add: 'add',
  addGroup: 'add-group',
  row: (place) => `row-${place}`,
  operator: 'operator',
  value: 'value',
  stand: 'stand',
  days: 'days',
  mode: 'mode',
  ask: 'ask',
};
const FIELDS: readonly FilterField[] = [
  { path: 'name', label: 'Name', type: 'text', operators: ['icontains', 'eq', 'in'] },
  { path: 'size', label: 'Size', type: 'number', operators: ['gt', 'in', 'isnull'] },
  {
    path: 'tags',
    label: 'Tags',
    type: 'picklist',
    operators: ['eq', 'contains', 'containsAny', 'containsAll'],
    many: true,
    options: [
      { value: 'new', label: 'New' },
      { value: 'old', label: 'Old' },
    ],
  },
  { path: 'due', label: 'Due', type: 'date', operators: ['gte', 'within'] },
  { path: 'paid', label: 'Paid', type: 'boolean', operators: ['eq'] },
  { path: 'secret', label: 'Secret', type: 'text', operators: [] },
];

let now: FilterTree | undefined;
const edits: FilterEdit[] = [];
function Editor({ start, asks, bindings }: { start?: FilterTree; asks?: FilterAsks; bindings?: boolean }): ReactNode {
  const [filter, setFilter] = useState(start);
  now = filter;
  return (
    <FilterEditor
      label="Filters"
      groups
      fields={FIELDS}
      filter={filter}
      onEdit={(edit) => {
        edits.push(edit);
        setFilter((was) => edited(was, edit));
      }}
      operatorLabel={(op) => op}
      asks={asks}
      bindings={bindings}
      testIds={IDS}
    />
  );
}
const one = (field: string, op: string, value: unknown): FilterTree => ({ all: [{ field, op, value }] });
const show = (start: FilterTree, bindings = false): void => {
  renderBlock(<Editor start={start} bindings={bindings} />, { server: dealsServer() });
};
const choose = (id: string, value: string): void => {
  fireEvent.change(screen.getByTestId(id), { target: { value } });
};
const operators = (): (string | null)[] =>
  within(screen.getByTestId('operator'))
    .getAllByRole('option')
    .map(({ textContent }) => textContent);

describe('the filter editor (spec p8/45)', () => {
  it('offers the comparisons a field is served with, in their order, and no field without any', async () => {
    show(one('due', 'gte', '2026-12-31'));
    expect(operators()).toEqual(['gte', 'within']);
    fireEvent.click(screen.getByRole('combobox', { name: 'Add a condition' }));
    await screen.findByRole('option', { name: 'Size' });
    expect(screen.queryByRole('option', { name: 'Secret' })).toBeNull();
  });

  it('a condition it cannot write stays as stored', () => {
    const stored: FilterTree = {
      all: [
        { field: 'size', op: 'neq', value: 3 },
        { field: 'size', op: 'gt', value: { $state: 'least' } },
        { field: 'due', op: 'gte', value: { $today: 'P1M' } },
        { field: 'gone', op: 'eq', value: ['a', 'b'] },
        { field: 'paid', op: 'eq', value: true },
      ],
    };
    show(stored);
    const row = (place: number) => within(screen.getByTestId(`row-${place}`));
    // A comparison that is no longer served.
    expect(row(0).getByTestId('operator')).toHaveValue('neq');
    expect(row(0).getByTestId('value')).toHaveValue('3');
    expect(row(0).getByTestId('value')).toHaveAttribute('readonly');
    // A binding, a token this editor does not write, a field that is gone.
    expect(row(1).getByTestId('value')).toHaveValue('{"$state":"least"}');
    expect(row(2).getByTestId('value')).toHaveValue('today P1M');
    expect(row(2).getByTestId('stand')).toHaveValue('kept');
    expect(row(3).getByTestId('value')).toHaveValue('a, b');
    expect(row(3).getByTestId('operator')).toBeDisabled();
    fireEvent.change(row(4).getByTestId('value'), { target: { value: 'false' } });
    expect(now).toEqual({
      all: [...(stored as { all: unknown[] }).all.slice(0, 4), { field: 'paid', op: 'eq', value: false }],
    });
    // Until the person changes that row.
    fireEvent.change(row(0).getByTestId('operator'), { target: { value: 'gt' } });
    expect((now as { all: unknown[] }).all[0]).toEqual({ field: 'size', op: 'gt', value: 3 });
    fireEvent.change(row(2).getByTestId('stand'), { target: { value: 'today' } });
    expect((now as { all: unknown[] }).all[2]).toEqual({ field: 'due', op: 'gte', value: { $today: 'P0D' } });
  });

  it('writes several values: typed with commas, or ticked', async () => {
    const user = userEvent.setup();
    show(one('size', 'in', []));
    await user.type(screen.getByTestId('value'), '1, 20');
    expect(screen.getByTestId('value')).toHaveValue('1, 20');
    expect(now).toEqual(one('size', 'in', [1, 20]));
    await user.type(screen.getByTestId('value'), ', ');
    expect(screen.getByTestId('value')).toHaveValue('1, 20, ');
  });

  it('a field that holds several values is compared with several', () => {
    show(one('tags', 'containsAny', ['gone']));
    // A value that left the picklist is still there.
    expect(screen.getByRole('checkbox', { name: 'gone' })).toBeChecked();
    fireEvent.click(screen.getByRole('checkbox', { name: 'New' }));
    expect(now).toEqual(one('tags', 'containsAny', ['gone', 'new']));
    choose('operator', 'eq');
    expect(now).toEqual(one('tags', 'eq', ['gone', 'new']));
    choose('operator', 'contains');
    expect(now).toEqual(one('tags', 'contains', 'gone'));
  });

  it('writes a period and two dates', () => {
    show(one('due', 'within', { preset: 'this-year' }));
    choose('value', 'between');
    fireEvent.change(screen.getByLabelText('First day'), { target: { value: '2026-01-10' } });
    fireEvent.change(screen.getByLabelText('Last day'), { target: { value: '2026-01-31' } });
    expect(now).toEqual(one('due', 'within', { from: '2026-01-10', to: '2026-02-01' }));
  });

  it('writes a stored binding where its owner has them', () => {
    show(one('name', 'eq', 'a'), true);
    choose('stand', 'binding');
    choose('value', '{"$state": "na');
    expect(screen.getByTestId('value')).toHaveAttribute('aria-invalid', 'true');
    choose('value', '{"$state": "name"}');
    expect(now).toEqual(one('name', 'eq', { $state: 'name' }));
    expect(screen.getByTestId('value')).toHaveValue('{"$state": "name"}');
  });

  it('joins conditions by all or any, in groups', () => {
    show(one('paid', 'eq', true));
    expect(screen.queryByTestId('mode')).toBeNull();
    fireEvent.click(screen.getByTestId('add-group'));
    const [whole] = screen.getAllByTestId('mode') as [HTMLElement];
    fireEvent.change(whole, { target: { value: 'any' } });
    expect(now).toEqual({
      any: [{ field: 'paid', op: 'eq', value: true }, { all: [{ field: 'name', op: 'icontains', value: '' }] }],
    });
    fireEvent.click(screen.getByRole('button', { name: 'Remove this group' }));
    expect(now).toEqual({ any: [{ field: 'paid', op: 'eq', value: true }] });
  });

  it('asks the reader where its owner has one', () => {
    const asks: FilterAsks = { askedOf: () => undefined, mayAsk: ({ op }) => op === 'eq' };
    renderBlock(<Editor start={one('name', 'eq', 'a')} asks={asks} />, { server: dealsServer() });
    fireEvent.click(screen.getByTestId('ask'));
    expect(edits.at(-1)).toMatchObject({ kind: 'ask', path: [0], on: true });
    choose('operator', 'icontains');
    expect(screen.queryByTestId('ask')).toBeNull();
  });
});

it('a list uses it flat: rows that choose their field, no groups, no asking', async () => {
  const onChange = vi.fn<(value: Condition[]) => void>();
  renderBlock(
    <FilterBuilder collection="deals" value={[{ field: 'title', op: 'eq', value: 'a' }]} onChange={onChange} />,
    { server: dealsServer() },
  );
  await waitFor(() => expect(screen.getByTestId('filter-add')).toBeEnabled());
  fireEvent.click(screen.getByTestId('filter-add'));
  expect(screen.getByTestId('filter-field-1')).toHaveTextContent('Choose a field');
  expect(screen.queryByText('Add a group')).toBeNull();
  expect(screen.queryByLabelText('Keep records that meet')).toBeNull();
  expect(screen.queryByRole('checkbox')).toBeNull();
  // A row nobody finished is no condition.
  expect(onChange).not.toHaveBeenCalled();
});
