import { screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { component, renderCoreView } from '../testing/coreView.tsx';
import { observedWidth } from '../testing/resize.ts';
import { createViewRegistry } from '../view-runtime/registry.tsx';

/** The copy the core reads for this control (kn-core's `ui-messages`, en). */
const MESSAGES = {
  'kn.tag-input.added': 'Added {label}',
  'kn.tag-input.done': 'Done',
  'kn.tag-input.max': 'At most {count} values can be chosen.',
  'kn.tag-input.placeholder': 'Add a value',
  'kn.tag-input.remove': 'Remove {label}',
  'kn.tag-input.removed': 'Removed {label}',
};

const OPTIONS = [
  { value: 'bug', label: 'Bug' },
  { value: 'idea', label: 'Idea' },
  { value: 'docs', label: 'Docs' },
];

/** The container's width: the size class follows it (p2/44 R2). */
function width(px: number) {
  observedWidth(px);
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue({
    width: px,
    height: 40,
    top: 0,
    left: 0,
    right: px,
    bottom: 40,
    x: 0,
    y: 0,
    toJSON: () => ({}),
  });
}

function open(initial: string[], props: Record<string, unknown> = {}) {
  return renderCoreView({
    registry: createViewRegistry(),
    manifest: { messages: MESSAGES },
    definition: {
      state: {
        labels: {
          schema: { type: 'array', items: { type: 'string', maxLength: 100 }, maxItems: 5 },
          default: initial,
        },
      },
      nodes: [component('labels', 'kn.tag-input', { state: 'labels', label: 'Labels', options: OPTIONS, ...props })],
    },
  });
}

afterEach(() => vi.restoreAllMocks());

describe('kn.tag-input through the core (kn-dev spec p2/45 R9–R11)', () => {
  it('maxItems says so; an inactive value shows raw; compact opens a sheet', async () => {
    width(320);
    const user = userEvent.setup();
    await open(['bug', 'retired'], { maxItems: 3 });
    const chips = screen.getAllByTestId('kn-tag-input-chip');
    expect(chips.map((chip) => chip.textContent)).toEqual(['Bug', 'retired']);
    // A value no option offers any more is kept and shown as it is stored.
    expect(chips[1]).toHaveAttribute('data-known', 'false');
    expect(screen.getByRole('button', { name: 'Remove retired' })).toBeInTheDocument();
    expect(screen.queryByText('At most 3 values can be chosen.')).toBeNull();

    // Compact: choosing opens a dialog with a checklist.
    await user.click(screen.getByRole('button', { name: /^Labels\b/ }));
    const sheet = await screen.findByTestId('kn-tag-input-sheet');
    expect(within(sheet).getByRole('checkbox', { name: 'Bug' })).toBeChecked();
    await user.click(within(sheet).getByRole('checkbox', { name: 'Idea' }));
    expect(screen.getAllByTestId('kn-tag-input-chip').map((chip) => chip.dataset.value)).toEqual([
      'bug',
      'retired',
      'idea',
    ]);
    // Full at three: the rest are disabled and the limit is said in text.
    expect(within(sheet).getByText('At most 3 values can be chosen.')).toBeInTheDocument();
    expect(within(sheet).getByRole('checkbox', { name: 'Docs' })).toBeDisabled();
    expect(screen.getByText('Added Idea')).toBeInTheDocument();
    await user.click(within(sheet).getByRole('button', { name: 'Done' }));
    expect(screen.queryByTestId('kn-tag-input-sheet')).toBeNull();
  });

  it('wider, a multi-select listbox; Backspace focuses the last chip, then removes it', async () => {
    width(900);
    const user = userEvent.setup();
    await open(['bug']);
    const input = screen.getByRole('combobox', { name: 'Labels' });
    await user.click(input);
    const listbox = screen.getByRole('listbox');
    expect(listbox).toHaveAttribute('aria-multiselectable', 'true');
    expect(within(listbox).getByRole('option', { name: 'Bug' })).toHaveAttribute('aria-selected', 'true');
    await user.click(within(listbox).getByRole('option', { name: 'Docs' }));
    expect(screen.getAllByTestId('kn-tag-input-chip').map((chip) => chip.textContent)).toEqual(['Bug', 'Docs']);

    input.focus();
    await user.keyboard('{Backspace}');
    const last = screen.getAllByTestId('kn-tag-input-chip')[1];
    expect(last).toHaveFocus();
    await user.keyboard('{Backspace}');
    expect(screen.getAllByTestId('kn-tag-input-chip').map((chip) => chip.textContent)).toEqual(['Bug']);
    expect(screen.getByText('Removed Docs')).toBeInTheDocument();
  });
});
