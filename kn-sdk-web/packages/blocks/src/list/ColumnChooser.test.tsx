import { screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { expect, it, vi } from 'vitest';
import { dealsServer } from '../testing/harness.tsx';
import { renderBlock } from '../testing/render.tsx';
import { ColumnChooser } from './ColumnChooser.tsx';

/** Kn-dev spec p8/40 R35. */
it('search and labels', async () => {
  const user = userEvent.setup();
  const onChange = vi.fn();
  renderBlock(<ColumnChooser collection="deals" value={['title', 'stage']} onChange={onChange} />, {
    server: dealsServer(),
  });
  await user.click(screen.getByTestId('column-chooser'));
  await screen.findByTestId('column-toggle-dueAt');
  const search = screen.getByRole('searchbox', { name: 'Search fields' });
  await user.type(search, 'DUE');
  await waitFor(() => expect(screen.getAllByRole('checkbox')).toHaveLength(1));
  // The label, never the stored name.
  expect(screen.getByRole('checkbox', { name: 'Due at' })).not.toBeChecked();
  expect(screen.queryByText('dueAt')).not.toBeInTheDocument();
  await user.click(screen.getByRole('checkbox', { name: 'Due at' }));
  expect(onChange).toHaveBeenLastCalledWith(['title', 'stage', 'dueAt']);
  await user.clear(search);
  await user.type(search, 'nothing like it');
  expect(screen.getByText('No field matches')).toBeInTheDocument();
  await user.clear(search);
  // Reordering still works on the whole list.
  await user.click(screen.getByTestId('column-up-stage'));
  expect(onChange).toHaveBeenLastCalledWith(['stage', 'title']);
});
