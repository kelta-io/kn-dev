import { screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { ChoiceInputNode } from './ChoiceInput.tsx';
import { component, renderCoreView, text } from './testing/coreView.tsx';
import { createViewRegistry, type ViewRegistryEntry } from './view-runtime/registry.tsx';

const base = createViewRegistry();
const registry = new Map([
  ...base,
  ['kn.choice-input', { ...(base.get('kn.choice-input') as ViewRegistryEntry), Component: ChoiceInputNode as never }],
]);

const OPTIONS = [
  { value: 'LOW', label: 'Low' },
  { value: 'HIGH', label: 'High' },
];

describe('kn.choice-input through the core (kn-dev spec p6/06 C17, p2/46 R25)', () => {
  it('is named by its label and writes the chosen value; no choice writes null', async () => {
    const user = userEvent.setup();
    await renderCoreView({
      registry,
      definition: {
        state: { priority: { schema: { type: ['string', 'null'], maxLength: 10 }, default: null } },
        nodes: [
          component('prio', 'kn.choice-input', { state: 'priority', label: 'Priority', options: OPTIONS }),
          text('echo', { $state: 'priority' }),
        ],
      },
    });
    const select = screen.getByRole('combobox', { name: 'Priority' });
    expect(select).toHaveAttribute('data-testid', 'view-node-prio-field-control');
    expect(select).toHaveValue('');
    await user.selectOptions(select, 'High');
    expect(screen.getByTestId('view-node-echo').textContent).toBe('HIGH');
    expect(select).toHaveValue('HIGH');
    await user.selectOptions(select, 'Choose…');
    expect(screen.getByTestId('view-node-echo').textContent).toBe('');
    expect(select).toHaveValue('');
  });

  it('shows the value the entry starts with; no choice clears a non-nullable entry to the empty string', async () => {
    const user = userEvent.setup();
    await renderCoreView({
      registry,
      definition: {
        state: { priority: { schema: { type: 'string', maxLength: 10 }, default: 'LOW' } },
        nodes: [
          component('prio', 'kn.choice-input', {
            state: 'priority',
            label: 'Priority',
            options: OPTIONS,
            required: true,
          }),
          text('echo', { $state: 'priority' }),
        ],
      },
    });
    const select = screen.getByRole('combobox', { name: /Priority/ });
    expect(select).toHaveValue('LOW');
    expect(screen.getByTestId('view-node-echo').textContent).toBe('LOW');
    await user.selectOptions(select, 'Choose…');
    expect(screen.getByTestId('view-node-echo').textContent).toBe('');
    expect(select).toHaveValue('');
  });
});
