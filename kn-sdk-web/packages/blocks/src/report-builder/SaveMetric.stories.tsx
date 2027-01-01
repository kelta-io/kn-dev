import type { Story, StoryDefault } from '@ladle/react';
import { FakeBlocks, sampleServer } from '../testing/harness.tsx';
import { useOpened } from '../testing/opened.ts';
import { fakePort, loadedOf, START } from '../testing/reportBuilder.ts';
import { ReportCore } from '../testing/reportCore.tsx';
import { ReportBuilder } from './ReportBuilder.tsx';
import type { Report } from './types.ts';

/** A value of the builder saved as a metric (kn-dev spec p11/07 R14): offered, and off with why. */
export default {
  title: 'blocks/ReportBuilder/SaveMetric',
  meta: { components: ['kn.report-builder'] },
} satisfies StoryDefault;

const [ORDERS] = START.datasets;
/** Counted for a period, which stays in the report, with a filter a metric can hold. */
const COUNTED = {
  ...START,
  datasets: [
    {
      ...ORDERS,
      filter: {
        all: [
          { field: 'placedAt', op: 'within', value: { preset: 'this-year' } },
          { field: 'region', op: 'in', value: ['north', 'south'] },
          { field: 'quantity', op: 'gt', value: 2 },
        ],
      },
      values: [{ key: 'orders', fn: 'count', label: 'Big orders' }],
    },
  ],
} as unknown as Report;

const PORT = fakePort({ load: async () => loadedOf(COUNTED) });
/** The report as it starts sums money, which no metric does. */
const REFUSED = fakePort();

const Builder = ({ port }: { readonly port: typeof PORT }) => (
  <FakeBlocks server={sampleServer()}>
    <ReportCore>
      <div className="p-4">
        <ReportBuilder port={port} report="rpt_1" />
      </div>
    </ReportCore>
  </FakeBlocks>
);

export const Dialog: Story = () => {
  // The settings are those of the value pressed first.
  useOpened('kn-report-builder-save-metric');
  return <Selected port={PORT} />;
};

export const Refused: Story = () => <Selected port={REFUSED} />;

function Selected({ port }: { readonly port: typeof PORT }) {
  useOpened('kn-report-builder-chip');
  return <Builder port={port} />;
}
