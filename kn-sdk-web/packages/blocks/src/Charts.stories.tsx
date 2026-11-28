import type { Story, StoryDefault } from '@ladle/react';
import { Chart } from './chart/Chart.tsx';
import { DateRangeInput } from './date-range/DateRangeInput.tsx';
import { Stat } from './stat/Stat.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';
import { StaticSources } from './testing/sources.tsx';
import { fakeStatePort, WithState } from './testing/statePort.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/Charts',
  meta: { components: ['kn.chart', 'kn.stat', 'kn.date-range-input'] },
} satisfies StoryDefault;

const HOUR = 3_600_000;
const START = Date.UTC(2026, 2, 31, 0);

const hourly = (statuses: readonly string[]) => ({
  data: {
    type: 'record-aggregates',
    id: 'a',
    attributes: {
      timeBucket: 'hour',
      timeZone: 'UTC',
      groups: Array.from({ length: 12 }, (_, i) => i).flatMap((i) =>
        statuses.map((status, s) => ({
          key: { openedAt: new Date(START + i * HOUR).toISOString(), status },
          count: ((i * (s + 2)) % 7) + s,
        })),
      ),
    },
  },
});

const byStatus = {
  data: {
    type: 'record-aggregates',
    id: 'b',
    attributes: {
      total: 9,
      groups: [
        { key: { status: 'open' }, label: { status: 'Open' }, count: 5 },
        { key: { status: 'closed' }, label: { status: 'Closed' }, count: 3 },
        { key: { status: null }, label: { status: '(empty)' }, count: 1 },
      ],
    },
  },
};

const ranges = () =>
  fakeStatePort({
    from: { schema: { type: ['string', 'null'], maxLength: 40 }, default: null },
    to: { schema: { type: ['string', 'null'], maxLength: 40 }, default: null },
  });

const sources = (values: Readonly<Record<string, unknown>>) => (
  <FakeBlocks server={sampleServer()}>
    <StaticSources sources={values}>
      <WithState port={ranges()}>
        <div className="flex max-w-3xl flex-col gap-4 p-4">
          <DateRangeInput
            fromState="from"
            toState="to"
            presets={['1h', '24h', '7d', '30d', '90d', 'this-month', 'last-month']}
          />
          <div className="flex gap-3">
            <Stat label="Open" value={9} compare={6} format={{ kind: 'integer' }} />
            <Stat
              label="Response time"
              value="1200"
              compare="1500"
              goodDirection="down"
              format={{ kind: 'duration' }}
            />
          </div>
          <Chart
            title="Tickets per hour"
            kind="line"
            source="series"
            rows={['data', 'attributes', 'groups']}
            x={['key', 'openedAt']}
            xType="time"
            seriesBy={['key', 'status']}
            measures={[{ value: ['count'], label: 'Tickets' }]}
          />
          <Chart
            title="By status"
            source="statuses"
            rows={['data', 'attributes', 'groups']}
            x={['key', 'status']}
            xLabel={['label', 'status']}
            measures={[{ value: ['count'], label: 'Tickets' }]}
          />
        </div>
      </WithState>
    </StaticSources>
  </FakeBlocks>
);

export const Default: Story = () => sources({ series: hourly(['open', 'closed']), statuses: byStatus });

export const Empty: Story = () =>
  sources({ series: { data: { attributes: { groups: [] } } }, statuses: { data: { attributes: { groups: [] } } } });

export const Loading: Story = () => sources({ series: 'pending', statuses: 'pending' });

export const Failed: Story = () => sources({ series: 'error', statuses: 'error' });
