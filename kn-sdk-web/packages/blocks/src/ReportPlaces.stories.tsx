import type { RenderModelHomeReports, RenderModelRecordReports, RenderModelReport } from '@kn/protocol';
import type { Story, StoryDefault } from '@ladle/react';
import type { ReactNode } from 'react';
import home from './report/conformance/kn.home-reports.json' with { type: 'json' };
import record from './report/conformance/kn.record-reports.json' with { type: 'json' };
import report from './report/conformance/kn.report.json' with { type: 'json' };
import card from './report/conformance/kn.report-page.card.json' with { type: 'json' };
import embed from './report/conformance/kn.report-page.embed.json' with { type: 'json' };
import { HomeReportsNode } from './report/HomeReports.tsx';
import { RecordReportsNode } from './report/RecordReports.tsx';
import { ReportNode } from './report/Report.tsx';
import { EmbeddedCore } from './testing/embedded.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';
import { useOpened } from './testing/opened.ts';
import { fixtureNode, readable } from './testing/reportFixture.ts';

/** Keyboard and ARIA notes: the descriptors' `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/ReportPlaces',
  meta: {
    components: [
      'kn.report',
      'kn.record-reports',
      'kn.home-reports',
      'kn.report-page',
      'kn.stat',
      'kn.chart',
      'kn.pivot',
      'kn.date-range-input',
      'kn.choice-input',
      'kn.text-input',
    ],
    // What a report draws inside: the page's own nodes, as the core drew them.
    nodes: [
      'kn.report-page',
      'kn.stat',
      'kn.chart',
      'kn.pivot',
      'kn.date-range-input',
      'kn.choice-input',
      'kn.text-input',
    ],
  },
} satisfies StoryDefault;

const node = {
  testId: 'view-node-n',
  nodeId: 'n',
  props: {},
  slots: {},
  slotIds: {},
  on: {},
  dispatch: () => {},
  pending: false,
};

const EMBED = readable(embed);
const CARD = readable(card);

function Place({ of = EMBED, steps = 3, children }: { of?: unknown; steps?: number; children: ReactNode }): ReactNode {
  return (
    <FakeBlocks server={sampleServer()}>
      <EmbeddedCore fixture={of} steps={steps}>
        {children}
      </EmbeddedCore>
    </FakeBlocks>
  );
}

const reportModel = readable(fixtureNode(report, 'report-0').model as RenderModelReport);
const recordModel = readable(fixtureNode(record, 'record-reports').model as RenderModelRecordReports);
const homeModel = (steps: number): RenderModelHomeReports =>
  readable(fixtureNode(home, 'home', steps).model as RenderModelHomeReports);

export const Embedded: Story = () => (
  <Place>
    <ReportNode {...node} model={reportModel} />
  </Place>
);

export const Loading: Story = () => (
  <Place>
    <ReportNode {...node} model={{ status: 'loading' }} />
  </Place>
);

export const RunFailed: Story = () => (
  <Place steps={5}>
    <ReportNode {...node} model={reportModel} />
  </Place>
);

export const RecordTab: Story = () => (
  <Place>
    <RecordReportsNode {...node} model={recordModel} />
  </Place>
);

export const OnHome: Story = () => (
  <Place of={CARD}>
    <HomeReportsNode {...node} model={homeModel(3)} />
  </Place>
);

export const HomeWithNone: Story = () => (
  <Place of={CARD}>
    <HomeReportsNode {...node} model={{ ...homeModel(3), cards: [] }} />
  </Place>
);

export const HomeMenu: Story = () => {
  useOpened('kn-home-reports-menu');
  return (
    <Place of={CARD}>
      <HomeReportsNode {...node} model={homeModel(3)} />
    </Place>
  );
};

export const AddOne: Story = () => (
  <Place of={CARD}>
    <HomeReportsNode {...node} model={homeModel(9)} />
  </Place>
);
