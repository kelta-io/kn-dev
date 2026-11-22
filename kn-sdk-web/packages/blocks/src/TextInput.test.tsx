import { act, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { TextInput } from './TextInput.tsx';
import { fakeStatePort, WithState } from './testing/statePort.tsx';

describe('TextInput (kn-dev spec p6/06 C17)', () => {
  it('is named by its label and writes each edit to its state entry', async () => {
    const user = userEvent.setup();
    const port = fakeStatePort({ replyBody: { schema: { type: 'string', maxLength: 50 }, default: '' } });
    render(
      <WithState port={port}>
        <TextInput state="replyBody" label="Reply" required />
      </WithState>,
    );
    const box = screen.getByRole('textbox', { name: /Reply/ });
    expect(box).toHaveAttribute('data-testid', 'text-input-control');
    expect(box).toHaveAttribute('aria-required', 'true');
    expect(box).toHaveAttribute('maxlength', '50');
    await user.type(box, 'Hi');
    expect(port.values().replyBody).toBe('Hi');
    expect(box).toHaveValue('Hi');
  });

  it('shows what the entry holds, so a reset clears it', () => {
    const port = fakeStatePort({ note: { schema: { type: ['string', 'null'], maxLength: 50 }, default: 'draft' } });
    render(
      <WithState port={port}>
        <TextInput state="note" label="Note" multiline rows={6} maxLength={10} />
      </WithState>,
    );
    const area = screen.getByRole('textbox', { name: 'Note' });
    expect(area.tagName).toBe('TEXTAREA');
    expect(area).toHaveAttribute('rows', '6');
    // The smaller of the prop and the entry's own limit.
    expect(area).toHaveAttribute('maxlength', '10');
    expect(area).toHaveValue('draft');
    act(() => {
      port.write('note', null);
    });
    expect(area).toHaveValue('');
  });

  it('keeps its own value outside a view', async () => {
    const user = userEvent.setup();
    render(<TextInput state="free" label="Free text" placeholder="Type here" />);
    const box = screen.getByRole('textbox', { name: 'Free text' });
    expect(box).toHaveAttribute('placeholder', 'Type here');
    await user.type(box, 'abc');
    expect(box).toHaveValue('abc');
  });
});
