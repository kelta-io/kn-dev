import { screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { ChoiceInput } from './ChoiceInput.tsx';
import { renderBlock } from './testing/render.tsx';
import { fakeStatePort, WithState } from './testing/statePort.tsx';

const OPTIONS = [
  { value: 'LOW', label: 'Low' },
  { value: 'HIGH', label: 'High' },
];

describe('ChoiceInput (kn-dev spec p6/06 C17)', () => {
  it('is named by its label and writes the chosen value', async () => {
    const user = userEvent.setup();
    const port = fakeStatePort({ priority: { schema: { type: ['string', 'null'], maxLength: 10 }, default: null } });
    renderBlock(
      <WithState port={port}>
        <ChoiceInput state="priority" label="Priority" options={OPTIONS} />
      </WithState>,
    );
    const select = screen.getByRole('combobox', { name: 'Priority' });
    expect(select).toHaveAttribute('data-testid', 'choice-input-control');
    expect(select).toHaveValue('');
    await user.selectOptions(select, 'High');
    expect(port.values().priority).toBe('HIGH');
    expect(select).toHaveValue('HIGH');
    // The first option is no choice: the nullable entry goes back to null.
    await user.selectOptions(select, 'Choose…');
    expect(port.values().priority).toBeNull();
  });

  it('clears a non-nullable entry to the empty string', async () => {
    const user = userEvent.setup();
    const port = fakeStatePort({ priority: { schema: { type: 'string', maxLength: 10 }, default: 'LOW' } });
    renderBlock(
      <WithState port={port}>
        <ChoiceInput state="priority" label="Priority" options={OPTIONS} required />
      </WithState>,
    );
    const select = screen.getByRole('combobox', { name: /Priority/ });
    expect(select).toHaveValue('LOW');
    await user.selectOptions(select, 'Choose…');
    expect(port.values().priority).toBe('');
  });
});
