import { I18nProvider } from '@kn/ui';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { FakeBlocks, sampleServer } from '../testing/harness.tsx';
import { MESSAGES } from '../testing/render.tsx';
import { StaticSources } from '../testing/sources.tsx';
import { IntervalTree } from './IntervalTree.tsx';
import { layout, ticks } from './tree.ts';

afterEach(cleanup);

const PATHS = { id: ['id'], parent: ['parentId'], start: ['start'], duration: ['duration'], label: ['name'] };
const SPANS = [
  { id: 'c', parentId: 'a', name: 'query', start: 100, duration: 200 },
  { id: 'a', name: 'request', start: 0, duration: 400 },
  { id: 'b', parentId: 'a', name: 'auth', start: 10, duration: 50 },
  { id: 'd', parentId: 'c', name: 'pool', start: 110, duration: 10 },
];

describe('kn.interval-tree (kn-dev spec p4/16 G6)', () => {
  it('nesting', () => {
    const { rows } = layout(SPANS, PATHS);
    expect(rows.map((row) => [row.id, row.depth])).toEqual([
      ['a', 0],
      ['b', 1],
      ['c', 1],
      ['d', 2],
    ]);
    // An unknown parent is a root; a cycle is broken at the row; a row without a start is left out.
    const odd = layout(
      [
        { id: 'x', parentId: 'gone', start: 0, duration: 10 },
        { id: 'p', parentId: 'q', start: 1, duration: 1 },
        { id: 'q', parentId: 'p', start: 2, duration: 1 },
        { id: 'n', duration: 3 },
      ],
      PATHS,
    );
    expect(odd.rows.map((row) => row.id).sort()).toEqual(['p', 'q', 'x']);
    expect(odd.rows.every((row) => Number.isFinite(row.left))).toBe(true);
  });

  it('axis', () => {
    const { rows, span } = layout(SPANS, PATHS);
    expect(span).toBe(400);
    expect(ticks(span)).toEqual([0, 100, 200, 300, 400]);
    const query = rows.find((row) => row.id === 'c');
    expect(query?.left).toBe(25);
    expect(query?.width).toBe(50);
    // Date-time starts read as milliseconds.
    const timed = layout(
      [
        { id: 'a', start: '2026-11-27T10:00:00.000Z', duration: 1000 },
        { id: 'b', parentId: 'a', start: '2026-11-27T10:00:00.500Z', duration: 500 },
      ],
      PATHS,
    );
    expect(timed.rows.map((row) => row.left)).toEqual([0, 50]);
  });

  it('select', () => {
    render(
      <I18nProvider messages={MESSAGES}>
        <FakeBlocks server={sampleServer()}>
          <StaticSources sources={{ spans: { data: SPANS, meta: null, error: null } }}>
            <IntervalTree source="spans" select="span" title="Spans" />
          </StaticSources>
        </FakeBlocks>
      </I18nProvider>,
    );
    const rows = screen.getAllByTestId('interval-tree-row');
    expect(rows.map((row) => row.dataset.depth)).toEqual(['0', '1', '1', '2']);
    const button = rows[2]?.querySelector('button') as HTMLButtonElement;
    expect(button.getAttribute('aria-label')).toBe('query, 200 ms');
    fireEvent.click(button);
    expect(button.getAttribute('aria-pressed')).toBe('true');
    expect(screen.getByTestId('interval-tree-axis').textContent).toContain('400 ms');
  });
});
