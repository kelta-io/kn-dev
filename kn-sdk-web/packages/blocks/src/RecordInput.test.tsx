import { screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { RecordInput } from './RecordInput.tsx';
import { PEOPLE_RECORDS } from './testing/fixtures.ts';
import { renderBlock } from './testing/render.tsx';
import { fakeStatePort, WithState } from './testing/statePort.tsx';

const SAM = PEOPLE_RECORDS[0]?.id ?? '';

describe('RecordInput (kn-dev spec p6/06 C17)', () => {
  it('searches as the user and writes the chosen record id', async () => {
    const user = userEvent.setup();
    const port = fakeStatePort({ assignee: { schema: { type: ['string', 'null'], maxLength: 64 }, default: null } });
    const { server } = renderBlock(
      <WithState port={port}>
        <RecordInput
          state="assignee"
          label="Assignee"
          collection="people"
          displayFields={['name', 'email']}
          filters={{ email: 'sam@example.com' }}
        />
      </WithState>,
    );
    const box = screen.getByRole('combobox', { name: 'Assignee' });
    expect(box).toHaveAttribute('data-testid', 'record-input-control');
    await user.type(box, 'sam');
    const typed = () =>
      server.requests.find((request) => request.url.searchParams.get('filter[name][icontains]') === 'sam');
    await waitFor(() => expect(typed()).toBeDefined());
    expect(typed()?.path).toBe('/api/people');
    expect(typed()?.url.searchParams.get('filter[email][eq]')).toBe('sam@example.com');
    const option = await screen.findByRole('option', { name: 'Sam Rivera sam@example.com' });
    await user.click(option);
    expect(port.values().assignee).toBe(SAM);
    await waitFor(() => expect(box).toHaveValue('Sam Rivera sam@example.com'));
  });
});
