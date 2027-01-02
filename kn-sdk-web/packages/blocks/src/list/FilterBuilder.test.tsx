import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { type ReactNode, useState } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { relativeText } from '../filter/words.ts';
import { dealsServer } from '../testing/harness.tsx';
import { renderBlock } from '../testing/render.tsx';
import { FilterBuilder, FilterBuilderPanel } from './FilterBuilder.tsx';
import type { Condition } from './state.ts';
// The component loads this as a lazy chunk: loaded here, a query's wait never spends its time on it.
import '../field-binder/FieldPicker.tsx';

/**
 * A parent like `RecordListViews`: with no filter in the URL it hands the builder a new `[]` on
 * every render, and it writes the URL only after its debounce, so `value` lags the rows meanwhile.
 */
function Parent({ onChange }: { readonly onChange: (value: Condition[]) => void }): ReactNode {
  const [renders, setRenders] = useState(0);
  return (
    <>
      <button type="button" onClick={() => setRenders(renders + 1)}>
        rerender
      </button>
      <FilterBuilder collection="deals" value={[]} onChange={onChange} />
    </>
  );
}

/** Opens the row's field button and picks a field of its tree. */
async function chooseField(user: ReturnType<typeof userEvent.setup>, row: HTMLElement, name: string): Promise<void> {
  await user.click(within(row).getByRole('button', { name: /^Field/ }));
  await user.click(await screen.findByTestId(`field-binder-row-${name}`));
}

/** A parent whose value changes from outside, as a link or another view does. */
function Outside(): ReactNode {
  const [value, setValue] = useState<Condition[]>([]);
  return (
    <>
      <button type="button" onClick={() => setValue([{ field: 'stage', op: 'eq', value: 'won' }])}>
        link
      </button>
      <FilterBuilder collection="deals" value={value} onChange={() => {}} />
    </>
  );
}

describe('FilterBuilder', () => {
  // Gate run 46718814366, list-views.spec.ts: the list's fetch re-rendered the page inside the
  // filter debounce, and the rows being written were replaced by the URL's (none).
  it('keeps the rows being written when the parent re-renders with an equal value', async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    renderBlock(<Parent onChange={onChange} />, { server: dealsServer() });
    await waitFor(() => expect(screen.getByTestId('filter-add')).toBeEnabled());
    await user.click(screen.getByTestId('filter-add'));
    const first = screen.getByTestId('filter-row-0');
    await chooseField(user, first, 'stage');
    await user.selectOptions(within(first).getByLabelText('Value'), 'open');
    await user.click(screen.getByTestId('filter-add'));
    expect(screen.getByTestId('filter-row-1')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'rerender' }));
    expect(screen.getByTestId('filter-row-1')).toBeInTheDocument();
    expect(within(screen.getByTestId('filter-row-0')).getByLabelText('Value')).toHaveValue('open');
  });

  it('search and labels', async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    renderBlock(<FilterBuilder collection="deals" onChange={onChange} />, { server: dealsServer() });
    await waitFor(() => expect(screen.getByTestId('filter-add')).toBeEnabled());
    await user.click(screen.getByTestId('filter-add'));
    const row = screen.getByTestId('filter-row-0');
    await user.click(within(row).getByRole('button', { name: 'Field, Choose a field' }));
    await screen.findByTestId('field-binder-row-dueAt');
    // An end user sees labels only: no stored name, no path, no formula (kn-dev spec p8/40 R35).
    expect(screen.getByRole('treeitem', { name: 'Due at, Date and time' })).not.toHaveTextContent('dueAt');
    expect(screen.queryByTestId('field-binder-use-formula')).not.toBeInTheDocument();
    await user.keyboard('due');
    await waitFor(() => expect(screen.getAllByRole('treeitem')).toHaveLength(1));
    await user.keyboard('{Enter}');
    expect(within(row).getByRole('button', { name: 'Field, Due at' })).toBeInTheDocument();
    expect(within(row).getByLabelText('Operator')).toBeEnabled();
  });

  it('a condition it cannot write stays while another row changes (kn-dev spec p8/40 R8)', async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    const removed: Condition = { field: 'removed_field', op: 'eq', value: 'x' };
    renderBlock(
      <FilterBuilder
        collection="deals"
        value={[removed, { field: 'stage', op: 'eq', value: 'open' }]}
        onChange={onChange}
      />,
      { server: dealsServer() },
    );
    await waitFor(() => expect(screen.getByTestId('filter-add')).toBeEnabled());
    expect(screen.getByRole('button', { name: 'Field, removed_field' })).toBeInTheDocument();
    expect(onChange).not.toHaveBeenCalled();
    const value = within(screen.getByTestId('filter-row-1')).getByLabelText('Value');
    await user.selectOptions(value, 'won');
    expect(onChange).toHaveBeenLastCalledWith([removed, { field: 'stage', op: 'eq', value: 'won' }]);
  });

  it('still takes a new value from outside', async () => {
    const user = userEvent.setup();
    renderBlock(<Outside />, { server: dealsServer() });
    await waitFor(() => expect(screen.getByTestId('filter-add')).toBeEnabled());
    await user.click(screen.getByTestId('filter-add'));
    await user.click(screen.getByRole('button', { name: 'link' }));
    expect(screen.queryByTestId('filter-row-1')).toBeNull();
    expect(within(screen.getByTestId('filter-row-0')).getByLabelText('Value')).toHaveValue('won');
  });
});

/** A record list node's builder: the core answers filterRelative with the row's new value. */
function CoreModelRow({ onRelative }: { readonly onRelative: (key: number, value: unknown) => void }): ReactNode {
  // The core answers filterRelative with the row's new relative value.
  const [relative, setRelative] = useState<unknown>(undefined);
  return (
    <FilterBuilderPanel
      label="Filters"
      fields={[
        {
          value: 'owner',
          label: 'Owner',
          operators: [{ value: 'eq', label: 'equals' }],
          boolean: false,
          options: [],
          relative: 'user',
        },
      ]}
      rows={[{ key: 7, field: 'owner', op: 'eq', text: '', relative }]}
      onAdd={() => {}}
      onRemove={() => {}}
      onField={() => {}}
      onOperator={() => {}}
      onText={() => {}}
      onRelative={(key, value) => {
        onRelative(key, value);
        setRelative(value ?? undefined);
      }}
    />
  );
}

/** Kn-dev spec p8/18 Q1: a relative value, written without typing a duration. */
describe('FilterBuilder, relative values', () => {
  it('writes today plus or minus days on a date field, and goes back to a value', async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    renderBlock(<FilterBuilder collection="deals" onChange={onChange} />, { server: dealsServer() });
    await waitFor(() => expect(screen.getByTestId('filter-add')).toBeEnabled());
    await user.click(screen.getByTestId('filter-add'));
    const row = screen.getByTestId('filter-row-0');
    await chooseField(user, row, 'dueAt');
    await user.selectOptions(within(row).getByLabelText('Operator'), 'gte');
    await user.selectOptions(within(row).getByTestId('filter-relative-mode'), 'today');
    expect(onChange).toHaveBeenLastCalledWith([{ field: 'dueAt', op: 'gte', value: { $today: 'P0D' } }]);
    expect(within(row).queryByLabelText('Value')).toBeNull();
    const days = within(row).getByTestId('filter-relative-days');
    await user.clear(days);
    await user.type(days, '-14');
    expect(onChange).toHaveBeenLastCalledWith([{ field: 'dueAt', op: 'gte', value: { $today: '-P14D' } }]);
    await user.selectOptions(within(row).getByTestId('filter-relative-mode'), '');
    expect(within(row).getByLabelText('Value')).toBeInTheDocument();
    expect(onChange).toHaveBeenLastCalledWith([]);
  });

  it('shows a stored token in its mode, and offers none on a text field', async () => {
    renderBlock(
      <FilterBuilder
        collection="deals"
        value={[
          { field: 'dueAt', op: 'lte', value: { $today: 'P2W' } },
          { field: 'title', op: 'eq', value: 'Alpha' },
        ]}
      />,
      { server: dealsServer() },
    );
    const first = await screen.findByTestId('filter-row-0');
    await waitFor(() => expect(within(first).getByTestId('filter-relative-mode')).toHaveValue('today'));
    expect(within(first).getByTestId('filter-relative-days')).toHaveValue(14);
    expect(within(screen.getByTestId('filter-row-1')).queryByTestId('filter-relative-mode')).toBeNull();
  });

  it('draws the core model’s relative mode and sends filterRelative', async () => {
    const user = userEvent.setup();
    const onRelative = vi.fn();
    renderBlock(<CoreModelRow onRelative={onRelative} />, { server: dealsServer() });
    await user.selectOptions(screen.getByTestId('filter-relative-mode'), 'me');
    expect(onRelative).toHaveBeenLastCalledWith(7, { $user: 'id' });
    expect(screen.getByTestId('filter-relative-mode')).toHaveValue('me');
    expect(screen.queryByLabelText('Value')).toBeNull();
    await user.selectOptions(screen.getByTestId('filter-relative-mode'), '');
    expect(onRelative).toHaveBeenLastCalledWith(7, null);
    expect(screen.getByRole('combobox', { name: 'Value' })).toBeInTheDocument();
  });

  it('puts a relative value in words', () => {
    const t = (key: string, values?: Readonly<Record<string, string | number>>) =>
      `${key.replace('blocks.filterBuilder.relative.', '')}${values === undefined ? '' : JSON.stringify(values)}`;
    expect(relativeText({ $user: 'id' }, t)).toBe('me');
    expect(relativeText({ $today: 'P0D' }, t)).toBe('todayText');
    expect(relativeText({ $today: 'P14D' }, t)).toBe('after{"days":14}');
    expect(relativeText({ $today: '-P1W' }, t)).toBe('before{"days":7}');
    expect(relativeText({ $now: '-PT6H' }, t)).toBe('duration{"base":"nowText","duration":"-PT6H"}');
  });
});
