import { fireEvent, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { component, renderCoreView, text } from '../testing/coreView.tsx';
import { ToggleInputNode } from '../toggle/ToggleInput.tsx';
import { createViewRegistry } from '../view-runtime/registry.tsx';

const MESSAGES = { 'kn.slider-input.number': '{label}, exact value' };

describe('kn.slider-input and kn.toggle-input through the core (kn-dev spec p2/45 R6–R8)', () => {
  it('keys move by step and page at once, and write the entry after the pause', async () => {
    const harness = await renderCoreView({
      registry: createViewRegistry(),
      manifest: { messages: MESSAGES },
      definition: {
        state: { level: { schema: { type: 'integer', minimum: 0, maximum: 100 }, default: 20 } },
        nodes: [
          component('level', 'kn.slider-input', { state: 'level', label: 'Level', min: 0, max: 100, step: 5 }),
          text('echo', { $state: 'level' }),
        ],
      },
    });
    const thumb = screen.getByRole('slider', { name: 'Level' });
    expect(thumb).toHaveAttribute('aria-valuenow', '20');
    fireEvent.keyDown(thumb, { key: 'ArrowRight' });
    fireEvent.keyDown(thumb, { key: 'PageUp' });
    await harness.settle();
    expect(thumb).toHaveAttribute('aria-valuenow', '35');
    // Not yet written: the keyboard writes once it pauses (R8).
    expect(screen.getByTestId('view-node-echo').textContent).toBe('20');
    await waitFor(() => expect(screen.getByTestId('view-node-echo').textContent).toBe('35'), { timeout: 2000 });
    fireEvent.keyDown(thumb, { key: 'End' });
    await waitFor(() => expect(screen.getByTestId('view-node-echo').textContent).toBe('100'), { timeout: 2000 });

    // The number field snaps what is typed to the step and writes it at once.
    const number = screen.getByRole('spinbutton', { name: 'Level, exact value' });
    fireEvent.change(number, { target: { value: '43' } });
    fireEvent.keyDown(number, { key: 'Enter' });
    await harness.settle();
    expect(screen.getByTestId('view-node-echo').textContent).toBe('45');
  });

  it('a toggle is a switch named by its label; null shows off and the first change writes true', async () => {
    const user = userEvent.setup();
    const base = createViewRegistry();
    await renderCoreView({
      registry: base,
      definition: {
        state: { urgent: { schema: { type: ['boolean', 'null'] }, default: null } },
        nodes: [
          component('urgent', 'kn.toggle-input', { state: 'urgent', label: 'Urgent only', onLabel: 'On' }),
          text('echo', { $state: 'urgent' }),
        ],
      },
    });
    expect(base.get('kn.toggle-input')?.Component).toBe(ToggleInputNode);
    const toggle = screen.getByRole('switch', { name: 'Urgent only' });
    expect(toggle).toHaveAttribute('aria-checked', 'false');
    await user.click(toggle);
    expect(screen.getByTestId('view-node-echo').textContent).toBe('true');
    expect(toggle).toHaveAttribute('aria-checked', 'true');
    toggle.focus();
    await user.keyboard(' ');
    expect(screen.getByTestId('view-node-echo').textContent).toBe('false');
  });
});
