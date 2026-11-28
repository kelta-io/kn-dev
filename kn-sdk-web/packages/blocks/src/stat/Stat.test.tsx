/** `kn.stat`'s web renderer (kn-dev spec p2/43 R23, R25, R26). */
import { I18nProvider } from '@kn/ui';
import { cleanup, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { MESSAGES } from '../testing/render.tsx';
import { StaticSources } from '../testing/sources.tsx';
import { Stat, type StatProps } from './Stat.tsx';

afterEach(cleanup);

const total = (value: unknown) => ({ data: { attributes: { total: value } } });
const PREVIOUS = { $source: 'previous', path: ['data', 'attributes', 'total'] };

function mount(props: Partial<StatProps>, previous: unknown = total(2)) {
  render(
    <I18nProvider messages={MESSAGES}>
      <StaticSources sources={{ previous }}>
        <Stat label="Events" value={3} compare={PREVIOUS} format={{ kind: 'integer' }} {...props} />
      </StaticSources>
    </I18nProvider>,
  );
}

describe('kn.stat (kn-dev spec p2/43)', () => {
  it('shows the value and a delta with an arrow and text, never colour alone (R25)', () => {
    mount({});
    expect(screen.getByTestId('kn-stat-value').textContent).toBe('3');
    const delta = screen.getByTestId('kn-stat-delta');
    expect(delta.textContent).toContain('+50.0 % vs previous period');
    expect(delta.getAttribute('data-trend')).toBe('up');
    expect(delta.getAttribute('data-tone')).toBe('positive');
    expect(screen.getByTestId('kn-stat').getAttribute('aria-label')).toBe('Events, 3, +50.0 % vs previous period');
  });

  it('goodDirection down turns an increase negative; compare 0 shows the amount', () => {
    mount({ goodDirection: 'down' });
    expect(screen.getByTestId('kn-stat-delta').getAttribute('data-tone')).toBe('negative');
    cleanup();
    mount({}, total(0));
    expect(screen.getByTestId('kn-stat-delta').textContent).toContain('+3 vs previous period');
  });

  it('a pending comparison shows its own placeholder; a failed one hides only the delta (R26)', () => {
    mount({}, 'pending');
    expect(screen.getByTestId('kn-stat-value').textContent).toBe('3');
    expect(screen.getByTestId('kn-stat-delta-loading')).toBeTruthy();
    cleanup();
    mount({}, 'error');
    expect(screen.getByTestId('kn-stat-value').textContent).toBe('3');
    expect(screen.queryByTestId('kn-stat-delta')).toBeNull();
  });

  it('a value that is not a number shows a dash and says so (R23)', () => {
    mount({ value: { not: 'a number' } });
    expect(screen.getByTestId('kn-stat-value').textContent).toBe('—');
    expect(screen.getByTestId('kn-stat-not-a-number')).toBeTruthy();
    expect(screen.queryByTestId('kn-stat-delta')).toBeNull();
    cleanup();
    // A null side: no delta row.
    mount({ value: null });
    expect(screen.queryByTestId('kn-stat-delta')).toBeNull();
  });
});
