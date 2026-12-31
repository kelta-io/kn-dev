import type { RenderModelPivot, RenderModelReportPage } from '@kn/protocol';
import { Field, Input } from '@kn/ui';
import type { Story, StoryDefault } from '@ladle/react';
import type { ReactNode } from 'react';
import pivot from './report/conformance/kn.pivot.json' with { type: 'json' };
import compact from './report/conformance/kn.report-page.compact.json' with { type: 'json' };
import page from './report/conformance/kn.report-page.json' with { type: 'json' };
import messages from './report/conformance/kn.report-page.messages.json' with { type: 'json' };
import share from './report/conformance/kn.report-page.share.json' with { type: 'json' };
import { PivotNode } from './report/Pivot.tsx';
import { ReportPageNode } from './report/ReportPage.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';
import { fixtureNode, readable } from './testing/reportFixture.ts';
import { ChildNodeContext } from './view-runtime/runtime.ts';

/** Keyboard and ARIA notes: the descriptor's `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/ReportPage',
  meta: { components: ['kn.report-page', 'kn.pivot'] },
} satisfies StoryDefault;

/** What a node gets besides its model: these stories draw the core's fixture models, nothing reads. */
const node = (id: string) => ({
  testId: `view-node-${id}`,
  nodeId: id,
  props: {},
  slotIds: {},
  on: {},
  dispatch: () => {},
  pending: false,
});

const model = (fixture: unknown, steps: number): RenderModelReportPage =>
  readable(fixtureNode(fixture, 'report-page', steps).model as RenderModelReportPage);

const LABELS: Readonly<Record<string, string>> = {
  'report-param-0': 'Period',
  'report-param-1': 'Stage',
  'report-param-2': 'Above',
};

/** A parameter's input: in a page the runtime draws the core's own input node here. */
function Parameter({ id }: { readonly id: string }): ReactNode {
  return (
    <Field id={`story-${id}`} label={LABELS[id] ?? id}>
      {(aria) => <Input {...aria} readOnly value="" />}
    </Field>
  );
}

function Page({ of, body = pivot }: { readonly of: RenderModelReportPage; readonly body?: unknown }): ReactNode {
  const cross = readable(fixtureNode(body, 'cross', 4).model as RenderModelPivot);
  return (
    <FakeBlocks server={sampleServer()}>
      <ChildNodeContext.Provider value={Parameter}>
        <ReportPageNode
          {...node('report-page')}
          model={of}
          slots={{ children: <PivotNode {...node('cross')} model={cross} slots={{}} /> }}
        />
      </ChildNodeContext.Provider>
    </FakeBlocks>
  );
}

export const Default: Story = () => <Page of={model(page, 4)} />;

/** Before the report itself is read. */
export const Loading: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <ReportPageNode {...node('report-page')} model={undefined as unknown as RenderModelReportPage} slots={{}} />
  </FakeBlocks>
);

/** A new run keeps the last figures on screen. */
export const Running: Story = () => <Page of={{ ...model(page, 4), busy: true }} />;

/** The four tones of a notice; one page shows at most what applies. */
export const Notices: Story = () => {
  const of = model(messages, 8);
  const failed = {
    key: 'run',
    tone: 'danger' as const,
    text: "The report didn't load. Check your connection and try again.",
    action: 'Try again',
    dismissLabel: null,
  };
  const building = {
    key: 'action',
    tone: 'info' as const,
    text: "Building in the background. You can leave this page: it's here when you come back.",
    action: 'Stop',
    dismissLabel: null,
  };
  return <Page of={{ ...of, notices: [failed, building, ...of.notices] }} />;
};

export const Compact: Story = () => (
  <div style={{ maxWidth: 380 }}>
    <Page of={model(compact, 4)} body={compact} />
  </div>
);

export const CompactChoices: Story = () => (
  <div style={{ maxWidth: 380 }}>
    <Page of={model(compact, 5)} body={compact} />
  </div>
);

export const Rename: Story = () => <Page of={model(page, 8)} />;

export const Publish: Story = () => <Page of={model(page, 16)} />;

export const Share: Story = () => <Page of={model(share, 9)} />;

export const ShareWithEveryone: Story = () => <Page of={model(share, 13)} />;

export const Drill: Story = () => <Page of={model(pivot, 6)} />;
