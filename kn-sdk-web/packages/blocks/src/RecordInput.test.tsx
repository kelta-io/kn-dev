import { screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { RecordInputNode } from './RecordInput.tsx';
import { component, renderCoreView, text } from './testing/coreView.tsx';
import { PEOPLE, PEOPLE_RECORDS } from './testing/fixtures.ts';
import { createViewRegistry, type ViewRegistryEntry } from './view-runtime/registry.tsx';

const base = createViewRegistry();
const registry = new Map([
  ...base,
  ['kn.record-input', { ...(base.get('kn.record-input') as ViewRegistryEntry), Component: RecordInputNode as never }],
]);

const SAM = PEOPLE_RECORDS[0]?.id ?? '';
const ALEX = PEOPLE_RECORDS[1]?.id ?? '';

function definition(initial: string | null) {
  return {
    state: { assignee: { schema: { type: ['string', 'null'], maxLength: 64 }, default: initial } },
    nodes: [
      component('who', 'kn.record-input', {
        state: 'assignee',
        label: 'Assignee',
        collection: 'people',
        displayFields: ['name', 'email'],
        filters: { email: 'sam@example.com' },
      }),
      text('echo', { $state: 'assignee' }),
    ],
  };
}

describe('kn.record-input through the core (kn-dev spec p6/06 C17, p2/46 R25)', () => {
  it('searches as the user and writes the chosen record id', async () => {
    const user = userEvent.setup();
    const { server } = await renderCoreView({
      registry,
      definition: definition(null),
      server: { collections: [{ schema: PEOPLE, records: PEOPLE_RECORDS }], fieldTypes: [] },
    });
    const box = screen.getByRole('combobox', { name: 'Assignee' });
    expect(box).toHaveAttribute('data-testid', 'view-node-who-field-control');
    await user.type(box, 'sam');
    const typed = () =>
      server.requests.find((request) => request.url.searchParams.get('filter[name][icontains]') === 'sam');
    await waitFor(() => expect(typed()).toBeDefined());
    expect(typed()?.path).toBe('/api/people');
    expect(typed()?.url.searchParams.get('filter[email][eq]')).toBe('sam@example.com');
    expect(typed()?.url.searchParams.get('page[size]')).toBe('10');
    const option = await screen.findByRole('option', { name: 'Sam Rivera sam@example.com' });
    await user.click(option);
    expect(screen.getByTestId('view-node-echo').textContent).toBe(SAM);
    await waitFor(() => expect(box).toHaveValue('Sam Rivera sam@example.com'));
  });

  it('labels the record the entry starts with, and clearing writes null', async () => {
    const user = userEvent.setup();
    const { server } = await renderCoreView({
      registry,
      definition: definition(ALEX),
      server: { collections: [{ schema: PEOPLE, records: PEOPLE_RECORDS }], fieldTypes: [] },
    });
    const box = screen.getByRole('combobox', { name: 'Assignee' });
    await waitFor(() => expect(box).toHaveValue('Alex Kim alex@example.com'));
    expect(server.requests.some((request) => request.path === `/api/people/${ALEX}`)).toBe(true);
    await user.clear(box);
    expect(screen.getByTestId('view-node-echo').textContent).toBe('');
  });
});
