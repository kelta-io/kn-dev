import type { RenderModelChart, RenderModelStat } from '@kn/protocol';
import type { Story, StoryDefault } from '@ladle/react';
import { ChartNode } from './chart/Chart.tsx';
import { DateRangeInputNode } from './date-range/DateRangeInput.tsx';
import { StatNode } from './stat/Stat.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';
import { StoryCore } from './testing/StoryCore.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/Charts',
  meta: { components: ['kn.chart', 'kn.stat', 'kn.date-range-input'] },
} satisfies StoryDefault;

const HOUR = 3_600_000;
const START = Date.UTC(2026, 2, 31, 0);

/** The core's y scales for a domain 0..`high`: a nice step per tick count 2 to 8. */
type Ready = Extract<RenderModelChart, { data: 'ready' }>;

function yScales(high: number): Ready['yScales'] {
  return [2, 3, 4, 5, 6, 7, 8].map((count) => {
    const raw = high / count;
    const power = 10 ** Math.floor(Math.log10(raw));
    const step = [1, 2, 5, 10].map((f) => f * power).find((candidate) => candidate >= raw) ?? 10 * power;
    const top = Math.ceil(high / step);
    const ticks = Array.from({ length: top + 1 }, (_, k) => ({ value: k * step, label: String(k * step) }));
    return { count, min: 0, max: top * step, ticks };
  });
}

const empty = (kind: 'bar' | 'line'): RenderModelChart => ({
  data: 'ready',
  kind,
  stacked: false,
  series: [],
  xValues: [],
  truncated: null,
  empty: true,
  summary: { kind, series: [], pointCount: 0, first: null, last: null },
  hidden: [],
  xAxis: { bucket: null, labels: [], steps: [[]] },
  yScales: yScales(1),
});

const hourly = (statuses: readonly string[]): Ready => {
  const xValues = Array.from({ length: 12 }, (_, i) => {
    const time = START + i * HOUR;
    return { key: new Date(time).toISOString(), label: null, empty: false, time, text: `31 Mar, ${i}:00` };
  });
  const series = statuses.map((status, s) => {
    const values = xValues.map((_, i) => ((i * (s + 2)) % 7) + s);
    return {
      id: `s${s}`,
      label: status,
      empty: false,
      measure: 0,
      key: status,
      values,
      raw: values,
      texts: values.map(String),
    };
  });
  const all = xValues.map((_, i) => i);
  return {
    data: 'ready',
    kind: 'line',
    stacked: false,
    series,
    xValues,
    truncated: null,
    empty: false,
    summary: { kind: 'line', series: [...statuses], pointCount: 12, first: xValues[0], last: xValues[11] },
    hidden: [],
    xAxis: {
      bucket: 'hour',
      labels: xValues.map((_, i) => `${i}:00`),
      steps: [all, all.filter((i) => i % 3 === 0), all.filter((i) => i % 6 === 0)],
    },
    yScales: yScales(Math.max(...series.flatMap((one) => one.values))),
  };
};

const byStatus: Ready = {
  data: 'ready',
  kind: 'bar',
  stacked: false,
  series: [
    { id: 'm0', label: 'Tickets', empty: false, measure: 0, values: [5, 3, 1], raw: [5, 3, 1], texts: ['5', '3', '1'] },
  ],
  xValues: [
    { key: 'open', label: 'Open', empty: false, time: null, text: 'Open' },
    { key: 'closed', label: 'Closed', empty: false, time: null, text: 'Closed' },
    { key: null, label: '(empty)', empty: false, time: null, text: '(empty)' },
  ],
  truncated: null,
  empty: false,
  summary: {
    kind: 'bar',
    series: ['Tickets'],
    pointCount: 3,
    first: { key: 'open', label: 'Open', empty: false, time: null, text: 'Open' },
    last: { key: null, label: '(empty)', empty: false, time: null, text: '(empty)' },
  },
  hidden: [],
  xAxis: { bucket: null, labels: ['Open', 'Closed', '(empty)'], steps: [[0, 1, 2]] },
  yScales: yScales(5),
};

const OPEN: RenderModelStat = {
  value: { raw: 9, text: '9', readable: true },
  compare: 'value',
  delta: {
    absolute: '3',
    absoluteText: '+3',
    ratio: '0.5',
    shown: 'percent',
    percentText: '50.0',
    trend: 'up',
    tone: 'positive',
  },
};
const RESPONSE: RenderModelStat = {
  value: { raw: '1200', text: '20 min', readable: true },
  compare: 'value',
  delta: {
    absolute: '-300',
    absoluteText: '-5 min',
    ratio: '-0.2',
    shown: 'percent',
    percentText: '-20.0',
    trend: 'down',
    tone: 'positive',
  },
};

/** What a node gets besides its props and model: these stories draw fixed models, nothing reads. */
const node = (id: string) => ({
  testId: `view-node-${id}`,
  nodeId: id,
  slots: {},
  slotIds: {},
  on: {},
  dispatch: () => {},
  pending: false,
});

const CHART_PROPS = { rows: ['data', 'attributes', 'groups'], measures: [{ value: ['count'], label: 'Tickets' }] };

interface Models {
  readonly series: RenderModelChart;
  readonly statuses: RenderModelChart;
  readonly compare?: RenderModelStat['compare'];
}

const sources = ({ series, statuses, compare = 'value' }: Models) => (
  <FakeBlocks server={sampleServer()}>
    <StoryCore>
      <div className="flex max-w-3xl flex-col gap-4 p-4">
        <DateRangeInputNode
          testId="view-node-range"
          nodeId="range"
          props={{ fromState: 'from', toState: 'to' }}
          model={{
            presets: ['1h', '24h', '7d', '30d', '90d', 'this-month', 'last-month'].map((key) => ({
              key,
              text: null,
              selected: key === '24h',
            })),
            inline: 5,
            selected: '24h',
            custom: true,
            granularity: 'datetime',
            from: '2026-03-30T12:00',
            to: '2026-03-31T12:00',
            problem: null,
          }}
          slots={{}}
          slotIds={{}}
          on={{}}
          dispatch={() => {}}
          pending={false}
        />
        <div className="flex gap-3">
          <StatNode
            {...node('open')}
            props={{ label: 'Open' }}
            model={compare === 'value' ? OPEN : { ...OPEN, compare, delta: null }}
          />
          <StatNode
            {...node('response')}
            props={{ label: 'Response time', goodDirection: 'down' }}
            model={compare === 'value' ? RESPONSE : { ...RESPONSE, compare, delta: null }}
          />
        </div>
        <ChartNode
          {...node('perHour')}
          props={{ ...CHART_PROPS, title: 'Tickets per hour', kind: 'line', x: ['key', 'openedAt'], xType: 'time' }}
          model={series}
        />
        <ChartNode
          {...node('byStatus')}
          props={{ ...CHART_PROPS, title: 'By status', x: ['key', 'status'], xLabel: ['label', 'status'] }}
          model={statuses}
        />
      </div>
    </StoryCore>
  </FakeBlocks>
);

export const Default: Story = () => sources({ series: hourly(['open', 'closed']), statuses: byStatus });

export const Empty: Story = () => sources({ series: empty('line'), statuses: empty('bar') });

export const Loading: Story = () =>
  sources({ series: { data: 'pending' }, statuses: { data: 'pending' }, compare: 'pending' });

export const Failed: Story = () =>
  sources({ series: { data: 'error' }, statuses: { data: 'error' }, compare: 'error' });

/** The kinds of kn-dev spec p11/04 R27–R30, as the core models them. */
const hours = hourly(['Open', 'Closed', 'Waiting']);

/** The same counts as parts of each hour's whole. */
const percent: Ready = {
  ...hours,
  kind: 'bar',
  stacked: 'percent',
  series: hours.series.map((one) => ({
    ...one,
    shares: hours.xValues.map((_, x) => {
      const whole = hours.series.reduce((sum, other) => sum + (other.values[x] ?? 0), 0);
      return whole === 0 ? null : `${Math.round((100 * (one.values[x] ?? 0)) / whole)}%`;
    }),
  })),
  summary: { ...hours.summary, kind: 'bar' },
  yScales: [2, 4, 5, 8].map((count) => ({
    count,
    min: 0,
    max: 1,
    ticks: Array.from({ length: count + 1 }, (_, k) => ({ value: k / count, label: `${(100 * k) / count}%` })),
  })),
};

const target: Ready = {
  ...hours,
  kind: 'area',
  series: hours.series.slice(0, 2),
  summary: { ...hours.summary, kind: 'area', series: ['Open', 'Closed'] },
  reference: { kind: 'value', value: 4, text: '4', label: 'Target' },
};

const share: Ready = {
  ...byStatus,
  kind: 'share',
  summary: { ...byStatus.summary, kind: 'share' },
  share: {
    total: '9',
    parts: [
      { xIndex: 0, label: 'Open', text: '5', percent: '55.6%', share: 5 / 9, other: false },
      { xIndex: 1, label: 'Closed', text: '3', percent: '33.3%', share: 3 / 9, other: false },
      { xIndex: null, label: null, text: '1', percent: '11.1%', share: 1 / 9, other: true },
    ],
  },
};

const DEALS = [
  ['Ana', 2, 30],
  ['Ben', 5, 55],
  ['Chris', 7, 42],
  ['Dana', 9, 88],
  ['Eli', 4, 71],
  ['Fay', 11, 64],
] as const;
const people = DEALS.map(([name]) => ({ key: name, label: name, empty: false, time: null, text: name }));
const scatter: Ready = {
  ...byStatus,
  kind: 'scatter',
  series: ['North', 'South'].map((label, s) => {
    const values = DEALS.map(([, , won], i) => (i % 2 === s ? won : null));
    return {
      id: `r${s}`,
      label,
      empty: false,
      measure: 1,
      key: label,
      values,
      raw: values,
      texts: values.map((value) => (value === null ? '' : String(value))),
    };
  }),
  xValues: people,
  summary: { kind: 'scatter', series: ['North', 'South'], pointCount: 6, first: people[0], last: people[5] },
  xAxis: { bucket: null, labels: people.map((one) => one.text), steps: [[0, 1, 2, 3, 4, 5]] },
  across: {
    label: 'Calls',
    values: DEALS.map(([, calls]) => calls),
    texts: DEALS.map(([, calls]) => String(calls)),
  },
  xScales: yScales(11),
  yScales: yScales(88),
};

const kinds = () => (
  <FakeBlocks server={sampleServer()}>
    <StoryCore>
      <div className="grid max-w-5xl grid-cols-2 gap-6 p-4">
        {(
          [
            ['percent', 'Each hour as a whole', percent],
            ['target', 'Against the target', target],
            ['share', 'Share by status', share],
            ['scatter', 'Calls and deals won', scatter],
            ['instead', 'Asked for a share', { ...byStatus, instead: 'additive' }],
          ] as const
        ).map(([id, title, model]) => (
          <ChartNode
            key={id}
            {...node(id)}
            props={{
              ...CHART_PROPS,
              title,
              x: ['key', 'status'],
              ...(id === 'scatter'
                ? {
                    measures: [
                      { value: ['calls'], label: 'Calls' },
                      { value: ['won'], label: 'Won' },
                    ],
                  }
                : {}),
            }}
            model={model}
          />
        ))}
      </div>
    </StoryCore>
  </FakeBlocks>
);

export const Kinds: Story = kinds;
