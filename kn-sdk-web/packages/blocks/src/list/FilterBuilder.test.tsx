import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { type ReactNode, useState } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { dealsServer } from '../testing/harness.tsx';
import { renderBlock } from '../testing/render.tsx';
import { FilterBuilder } from './FilterBuilder.tsx';
import type { Condition } from './state.ts';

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
    await user.selectOptions(within(first).getByLabelText('Field'), 'stage');
    await user.type(within(first).getByLabelText('Value'), 'open');
    await user.click(screen.getByTestId('filter-add'));
    expect(screen.getByTestId('filter-row-1')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'rerender' }));
    expect(screen.getByTestId('filter-row-1')).toBeInTheDocument();
    expect(within(screen.getByTestId('filter-row-0')).getByLabelText('Value')).toHaveValue('open');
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
