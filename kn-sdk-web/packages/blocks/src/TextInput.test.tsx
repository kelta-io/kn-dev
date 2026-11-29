import { screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { TextInputNode } from './TextInput.tsx';
import { component, renderCoreView, text } from './testing/coreView.tsx';
import { createViewRegistry, type ViewRegistryEntry } from './view-runtime/registry.tsx';

const base = createViewRegistry();
const registry = new Map([
  ...base,
  ['kn.text-input', { ...(base.get('kn.text-input') as ViewRegistryEntry), Component: TextInputNode as never }],
]);

describe('kn.text-input through the core (kn-dev spec p6/06 C17, p2/46 R25)', () => {
  it('is named by its label and writes each edit to its state entry', async () => {
    const user = userEvent.setup();
    await renderCoreView({
      registry,
      definition: {
        state: { replyBody: { schema: { type: 'string', maxLength: 50 }, default: '' } },
        nodes: [
          component('reply', 'kn.text-input', { state: 'replyBody', label: 'Reply', required: true, maxLength: 20 }),
          text('echo', { $state: 'replyBody' }),
        ],
      },
    });
    const box = screen.getByRole('textbox', { name: /Reply/ });
    expect(box).toHaveAttribute('data-testid', 'view-node-reply-field-control');
    expect(box).toHaveAttribute('aria-required', 'true');
    expect(box).toHaveAttribute('maxlength', '20');
    await user.type(box, 'Hi');
    expect(screen.getByTestId('view-node-echo').textContent).toBe('Hi');
    expect(box).toHaveValue('Hi');
  });

  it('shows what the entry holds, as a text area', async () => {
    await renderCoreView({
      registry,
      definition: {
        state: { note: { schema: { type: ['string', 'null'], maxLength: 50 }, default: 'draft' } },
        nodes: [
          component('note', 'kn.text-input', {
            state: 'note',
            label: 'Note',
            multiline: true,
            rows: 6,
            placeholder: 'Type here',
          }),
        ],
      },
    });
    const area = screen.getByRole('textbox', { name: 'Note' });
    expect(area.tagName).toBe('TEXTAREA');
    expect(area).toHaveAttribute('rows', '6');
    expect(area).toHaveAttribute('placeholder', 'Type here');
    expect(area).toHaveValue('draft');
  });

  it('caps the text at the entry schema when it is smaller than the prop', async () => {
    await renderCoreView({
      registry,
      definition: {
        state: { note: { schema: { type: 'string', maxLength: 8 }, default: '' } },
        nodes: [component('note', 'kn.text-input', { state: 'note', label: 'Note', maxLength: 20 })],
      },
    });
    expect(screen.getByRole('textbox', { name: 'Note' })).toHaveAttribute('maxlength', '8');
  });
});
