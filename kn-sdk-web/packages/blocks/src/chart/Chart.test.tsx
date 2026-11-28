/** `kn.chart`'s web renderer (kn-dev spec p2/43 R17–R22). */
import { I18nProvider } from '@kn/ui';
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { MESSAGES } from '../testing/render.tsx';
import { StaticSources } from '../testing/sources.tsx';
import { fakeStatePort, WithState } from '../testing/statePort.tsx';
import { Chart, type ChartProps } from './Chart.tsx';

afterEach(cleanup);

const groups = (rows: readonly (readonly [string | null, string, number])[]) => ({
  data: {
    attributes: {
      groups: rows.map(([status, team, count]) => ({
        key: { status, team },
        label: { status: status ?? '(empty)' },
        count,
      })),
    },
  },
});

const RESULT = groups([
  ['open', 'a', 3],
  ['open', 'b', 1],
  ['closed', 'a', 2],
  [null, 'b', 1],
]);

const BASE: ChartProps = {
  title: 'By status',
  source: 'counts',
  rows: ['data', 'attributes', 'groups'],
  x: ['key', 'status'],
  xLabel: ['label', 'status'],
  measures: [{ value: ['count'], label: 'Tickets' }],
};

function mount(props: Partial<ChartProps> = {}, source: unknown = RESULT) {
  const port = fakeStatePort({ picked: { schema: { type: ['string', 'null'], maxLength: 40 }, default: null } });
  render(
    <I18nProvider messages={MESSAGES}>
      <StaticSources sources={{ counts: source }}>
        <WithState port={port}>
          <Chart {...BASE} {...props} />
        </WithState>
      </StaticSources>
    </I18nProvider>,
  );
  return port;
}

describe('kn.chart (kn-dev spec p2/43)', () => {
  it('draws one series group per measure, named from the data, with a table', () => {
    mount();
    const chart = screen.getByTestId('kn-chart');
    expect(within(chart).getAllByTestId('kn-chart-series')).toHaveLength(1);
    expect(screen.getByRole('img').getAttribute('aria-label')).toMatch(/^By status: Bar chart of Tickets, 3 points/);
    const table = screen.getByTestId('kn-chart-table');
    // A header row and one row per x value; the null key shows its label.
    expect(within(table).getAllByRole('row')).toHaveLength(4);
    expect(within(table).getByRole('rowheader', { name: '(empty)' })).toBeTruthy();
    const toggle = screen.getByTestId('kn-chart-table-toggle');
    expect(toggle.getAttribute('aria-expanded')).toBe('false');
    expect(table.className).toContain('sr-only');
    fireEvent.click(toggle);
    expect(toggle.getAttribute('aria-expanded')).toBe('true');
    expect(table.className).not.toContain('sr-only');
    // Every text is a text node: nothing loads a URL (R21).
    expect(chart.querySelectorAll('[href]')).toHaveLength(0);
  });

  it('a line series is one path at any point count (R22)', () => {
    const many = {
      data: {
        attributes: {
          groups: Array.from({ length: 300 }, (_, i) => ({
            key: { at: new Date(Date.UTC(2026, 0, 1) + i * 3_600_000).toISOString() },
            count: i % 5,
          })),
        },
      },
    };
    mount({ kind: 'line', x: ['key', 'at'], xLabel: undefined, xType: 'time' }, many);
    const series = screen.getAllByTestId('kn-chart-series');
    expect(series).toHaveLength(1);
    expect(series[0]?.tagName.toLowerCase()).toBe('path');
  });

  it('legend toggles a series and keeps one', () => {
    mount({ seriesBy: ['key', 'team'], x: ['key', 'status'] });
    const items = screen.getAllByTestId('kn-chart-legend-item');
    expect(items).toHaveLength(2);
    expect(screen.getAllByTestId('kn-chart-series')).toHaveLength(2);
    fireEvent.click(items[0] as HTMLElement);
    expect(items[0]?.getAttribute('aria-pressed')).toBe('false');
    expect(screen.getAllByTestId('kn-chart-series')).toHaveLength(1);
    // The last shown series cannot be hidden.
    fireEvent.click(items[1] as HTMLElement);
    expect(items[1]?.getAttribute('aria-pressed')).toBe('true');
    expect(screen.getAllByTestId('kn-chart-series')).toHaveLength(1);
    fireEvent.click(items[0] as HTMLElement);
    expect(screen.getAllByTestId('kn-chart-series')).toHaveLength(2);
  });

  it('drill-through writes the raw key; the same value or the null group writes null (R20)', () => {
    const onSelect = vi.fn();
    const port = mount({ selectState: 'picked', onSelect });
    const mark = (key: string) =>
      screen.getAllByTestId('kn-chart-mark').find((node) => node.getAttribute('data-x') === key);
    fireEvent.click(mark('closed') as Element);
    expect(port.values().picked).toBe('closed');
    fireEvent.click(mark('closed') as Element);
    expect(port.values().picked).toBeNull();
    fireEvent.click(mark('open') as Element);
    fireEvent.click(mark('') as Element);
    expect(port.values().picked).toBeNull();
    expect(onSelect).toHaveBeenCalledTimes(4);
  });

  it('one tab stop: arrows move a cursor a polite region reads; Enter chooses', () => {
    const port = mount({ selectState: 'picked' });
    const drawing = screen.getByRole('img');
    expect(drawing.getAttribute('tabindex')).toBe('0');
    fireEvent.keyDown(drawing, { key: 'End' });
    const readout = screen.getByTestId('kn-chart-readout');
    expect(readout.getAttribute('aria-live')).toBe('polite');
    expect(readout.textContent).toBe('(empty): Tickets 1');
    fireEvent.keyDown(drawing, { key: 'Home' });
    expect(readout.textContent).toBe('open: Tickets 3');
    fireEvent.keyDown(drawing, { key: 'ArrowRight' });
    fireEvent.keyDown(drawing, { key: 'Enter' });
    expect(port.values().picked).toBe('closed');
  });

  it('pending, error and empty states (R17)', () => {
    mount({}, 'pending');
    expect(screen.getByTestId('kn-chart-loading')).toBeTruthy();
    cleanup();
    mount({}, 'error');
    expect(screen.getByTestId('kn-chart-error')).toBeTruthy();
    cleanup();
    mount({}, groups([]));
    expect(screen.getByTestId('kn-chart-empty').textContent).toBe(MESSAGES['blocks.chart.empty']);
    cleanup();
    // Every value null is empty too.
    mount({ measures: [{ value: ['missing'], label: 'Tickets' }] });
    expect(screen.getByTestId('kn-chart-empty')).toBeTruthy();
  });

  it('shows the truncation caption past maxPoints (R15)', () => {
    mount({ maxPoints: 2 });
    expect(screen.getByTestId('kn-chart-truncated').textContent).toContain('2 of 3');
  });
});
