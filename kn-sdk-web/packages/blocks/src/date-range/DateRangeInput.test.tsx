/** `kn.date-range-input`'s web renderer through the core (kn-dev spec p2/43 R27–R32, p2/46 R25). */
import { fireEvent, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { component, renderCoreView, text } from '../testing/coreView.tsx';
import { PEOPLE, PEOPLE_RECORDS } from '../testing/fixtures.ts';
import { MESSAGES } from '../testing/render.tsx';
import { createViewRegistry, type ViewRegistryEntry } from '../view-runtime/registry.tsx';
import { DateRangeInputNode, type DateRangeInputProps } from './DateRangeInput.tsx';

const base = createViewRegistry();
const registry = new Map([
  ...base,
  [
    'kn.date-range-input',
    { ...(base.get('kn.date-range-input') as ViewRegistryEntry), Component: DateRangeInputNode as never },
  ],
]);

const entry = { schema: { type: ['string', 'null'], maxLength: 40 }, default: null } as const;
const NAMES = ['from', 'to', 'prevFrom', 'prevTo', 'preset'] as const;

beforeEach(() => {
  // The clock: 2026-03-31T12:00:00Z, UTC, weeks from Monday. Only `Date`: the core's timers stay real.
  vi.useFakeTimers({ toFake: ['Date'], now: new Date('2026-03-31T12:00:00Z') });
});
afterEach(() => {
  vi.useRealTimers();
});

async function mount(props: Partial<DateRangeInputProps> = {}) {
  // A prop set to undefined is left out, as a view definition would not have it.
  const nodeProps = Object.fromEntries(
    Object.entries({
      fromState: 'from',
      toState: 'to',
      previousFromState: 'prevFrom',
      previousToState: 'prevTo',
      presetState: 'preset',
      presets: ['1h', '24h', '7d', '30d', '90d', 'this-month', 'last-month'],
      ...props,
    }).filter(([, value]) => value !== undefined),
  );
  const harness = await renderCoreView({
    registry,
    server: { collections: [{ schema: PEOPLE, records: PEOPLE_RECORDS }], fieldTypes: [] },
    definition: {
      state: Object.fromEntries(NAMES.map((name) => [name, entry])),
      sources: {
        people: {
          kind: 'query',
          collection: 'people',
          select: ['name'],
          pageSize: 20,
          filter: { name: { icontains: { $state: 'from' } } },
        },
      },
      nodes: [
        component('range', 'kn.date-range-input', nodeProps),
        ...NAMES.map((name) => text(`v-${name}`, { $state: name })),
        text('total', { $source: 'people', path: ['meta', 'page', 'total'] }),
      ],
    },
  });
  const values = () =>
    Object.fromEntries(NAMES.map((name) => [name, screen.getByTestId(`view-node-v-${name}`).textContent]));
  const reads = () => harness.server.requests.filter((request) => request.path === '/api/people').length;
  return { ...harness, values, reads };
}

describe('kn.date-range-input (kn-dev spec p2/43)', () => {
  it('a preset writes every named entry (R32)', async () => {
    const view = await mount();
    fireEvent.click(screen.getByTestId('kn-date-range-preset-7d'));
    await view.settle();
    expect(view.values()).toEqual({
      from: '2026-03-24T12:00:00Z',
      to: '2026-03-31T12:00:00Z',
      prevFrom: '2026-03-17T12:00:00Z',
      prevTo: '2026-03-24T12:00:00Z',
      preset: '7d',
    });
    expect(screen.getByTestId('kn-date-range-preset-7d').getAttribute('aria-pressed')).toBe('true');
    expect(screen.getByTestId('kn-date-range-preset-24h').getAttribute('aria-pressed')).toBe('false');
  });

  it('custom range order refused; presets menu past inlinePresets', async () => {
    const view = await mount({ inlinePresets: 3 });
    const menu = screen.getByTestId('kn-date-range-more') as HTMLSelectElement;
    expect([...menu.options].map((option) => option.value)).toEqual(['', '30d', '90d', 'this-month', 'last-month']);
    fireEvent.change(menu, { target: { value: 'last-month' } });
    await view.settle();
    expect(view.values()).toMatchObject({ from: '2026-02-01T00:00:00Z', to: '2026-03-01T00:00:00Z' });
    expect(menu.value).toBe('last-month');

    fireEvent.click(screen.getByTestId('kn-date-range-custom'));
    fireEvent.change(screen.getByTestId('kn-date-range-from'), { target: { value: '2026-03-10T00:00' } });
    fireEvent.change(screen.getByTestId('kn-date-range-to'), { target: { value: '2026-03-09T00:00' } });
    fireEvent.click(screen.getByTestId('kn-date-range-apply'));
    await view.settle();
    expect(screen.getByRole('alert').textContent).toBe(MESSAGES['blocks.dateRange.order']);
    expect(view.values()).toMatchObject({ from: '2026-02-01T00:00:00Z', to: '2026-03-01T00:00:00Z' });

    fireEvent.change(screen.getByTestId('kn-date-range-to'), { target: { value: '2026-03-12T00:00' } });
    fireEvent.click(screen.getByTestId('kn-date-range-apply'));
    await view.settle();
    expect(view.values()).toEqual({
      from: '2026-03-10T00:00:00Z',
      to: '2026-03-12T00:00:00Z',
      prevFrom: '2026-03-08T00:00:00Z',
      prevTo: '2026-03-10T00:00:00Z',
      preset: '',
    });
    expect(screen.getByTestId('kn-date-range-custom').getAttribute('aria-pressed')).toBe('true');
    expect(screen.queryByTestId('kn-date-range-custom-range')).toBeNull();
  });

  it('the editor opens on the current range in the zone', async () => {
    const view = await mount();
    fireEvent.click(screen.getByTestId('kn-date-range-preset-7d'));
    await view.settle();
    fireEvent.click(screen.getByTestId('kn-date-range-custom'));
    expect(screen.getByTestId('kn-date-range-from')).toHaveValue('2026-03-24T12:00');
    expect(screen.getByTestId('kn-date-range-to')).toHaveValue('2026-03-31T12:00');
  });

  it('refresh rereads the bound sources even when nothing changed (R32)', async () => {
    const view = await mount();
    fireEvent.click(screen.getByTestId('kn-date-range-preset-24h'));
    await view.settle();
    const before = view.reads();
    fireEvent.click(screen.getByTestId('kn-date-range-refresh'));
    await view.settle();
    expect(view.reads()).toBe(before + 1);
  });

  it('shows the start preset of the props, 24h by default (R29)', async () => {
    const view = await mount({ defaultPreset: '30d' });
    expect(screen.getByTestId('kn-date-range-preset-30d').getAttribute('aria-pressed')).toBe('true');
    view.unmount();
    await mount({ presetState: undefined });
    expect(screen.getByTestId('kn-date-range-preset-24h').getAttribute('aria-pressed')).toBe('true');
  });
});
