/** `kn.date-range-input`'s web renderer (kn-dev spec p2/43 R27–R32). */
import { I18nProvider } from '@kn/ui';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { MESSAGES } from '../testing/render.tsx';
import { fakeStatePort, WithState } from '../testing/statePort.tsx';
import { DateRangeInput, type DateRangeInputProps } from './DateRangeInput.tsx';

afterEach(cleanup);

const entry = { schema: { type: ['string', 'null'], maxLength: 40 }, default: null } as const;

function mount(props: Partial<DateRangeInputProps> = {}) {
  // The fake clock: 2026-03-31T12:00:00Z, UTC, weeks from Monday.
  const port = fakeStatePort({ from: entry, to: entry, prevFrom: entry, prevTo: entry, preset: entry });
  render(
    <I18nProvider messages={MESSAGES}>
      <WithState port={port}>
        <DateRangeInput
          fromState="from"
          toState="to"
          previousFromState="prevFrom"
          previousToState="prevTo"
          presetState="preset"
          presets={['1h', '24h', '7d', '30d', '90d', 'this-month', 'last-month']}
          {...props}
        />
      </WithState>
    </I18nProvider>,
  );
  return port;
}

describe('kn.date-range-input (kn-dev spec p2/43)', () => {
  it('a preset writes every named entry in one commit (R32)', () => {
    const port = mount();
    fireEvent.click(screen.getByTestId('kn-date-range-preset-7d'));
    expect(port.values()).toEqual({
      from: '2026-03-24T12:00:00Z',
      to: '2026-03-31T12:00:00Z',
      prevFrom: '2026-03-17T12:00:00Z',
      prevTo: '2026-03-24T12:00:00Z',
      preset: '7d',
    });
    expect(port.writes).toHaveLength(5);
    expect(screen.getByTestId('kn-date-range-preset-7d').getAttribute('aria-pressed')).toBe('true');
    expect(screen.getByTestId('kn-date-range-preset-24h').getAttribute('aria-pressed')).toBe('false');
  });

  it('custom range order refused; presets menu past inlinePresets', () => {
    const port = mount({ inlinePresets: 3 });
    // Three buttons, the rest in the menu.
    expect(
      screen.getAllByRole('button', { pressed: false }).length +
        screen.getAllByRole('button', { pressed: true }).length,
    ).toBeGreaterThan(3);
    const menu = screen.getByTestId('kn-date-range-more') as HTMLSelectElement;
    expect([...menu.options].map((option) => option.value)).toEqual(['', '30d', '90d', 'this-month', 'last-month']);
    fireEvent.change(menu, { target: { value: 'last-month' } });
    expect(port.values().from).toBe('2026-02-01T00:00:00Z');
    expect(port.values().to).toBe('2026-03-01T00:00:00Z');
    expect(menu.value).toBe('last-month');

    const before = port.writes.length;
    fireEvent.click(screen.getByTestId('kn-date-range-custom'));
    fireEvent.change(screen.getByTestId('kn-date-range-from'), { target: { value: '2026-03-10T00:00' } });
    fireEvent.change(screen.getByTestId('kn-date-range-to'), { target: { value: '2026-03-09T00:00' } });
    fireEvent.click(screen.getByTestId('kn-date-range-apply'));
    expect(screen.getByRole('alert').textContent).toBe(MESSAGES['blocks.dateRange.order']);
    expect(port.writes).toHaveLength(before);

    fireEvent.change(screen.getByTestId('kn-date-range-to'), { target: { value: '2026-03-12T00:00' } });
    fireEvent.click(screen.getByTestId('kn-date-range-apply'));
    expect(port.values()).toMatchObject({
      from: '2026-03-10T00:00:00Z',
      to: '2026-03-12T00:00:00Z',
      prevFrom: '2026-03-08T00:00:00Z',
      prevTo: '2026-03-10T00:00:00Z',
      preset: null,
    });
    expect(screen.getByTestId('kn-date-range-custom').getAttribute('aria-pressed')).toBe('true');
  });

  it('refresh resolves the preset again and rereads the bound sources (R32)', () => {
    const port = mount();
    fireEvent.click(screen.getByTestId('kn-date-range-preset-24h'));
    const writes = port.writes.length;
    fireEvent.click(screen.getByTestId('kn-date-range-refresh'));
    expect(port.writes.length).toBe(writes + 5);
    expect(port.refreshed).toEqual([['from', 'to', 'prevFrom', 'prevTo', 'preset']]);
  });

  it('shows the start preset of the props, 24h by default (R29)', () => {
    mount({ defaultPreset: '30d' });
    expect(screen.getByTestId('kn-date-range-preset-30d').getAttribute('aria-pressed')).toBe('true');
    cleanup();
    mount({ presetState: undefined });
    expect(screen.getByTestId('kn-date-range-preset-24h').getAttribute('aria-pressed')).toBe('true');
  });
});
