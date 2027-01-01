import type { RenderModelPivot, RenderModelReportAsk, RenderModelReportPage } from '@kn/protocol';
import { Field, Input } from '@kn/ui';
import type { Story, StoryDefault } from '@ladle/react';
import type { ReactNode } from 'react';
import pivot from './report/conformance/kn.pivot.json' with { type: 'json' };
import library from './report/conformance/kn.report-ask.json' with { type: 'json' };
import compact from './report/conformance/kn.report-page.compact.json' with { type: 'json' };
import download from './report/conformance/kn.report-page.download.json' with { type: 'json' };
import draft from './report/conformance/kn.report-page.draft.json' with { type: 'json' };
import questions from './report/conformance/kn.report-page.draft-questions.json' with { type: 'json' };
import page from './report/conformance/kn.report-page.json' with { type: 'json' };
import messages from './report/conformance/kn.report-page.messages.json' with { type: 'json' };
import share from './report/conformance/kn.report-page.share.json' with { type: 'json' };
import summary from './report/conformance/kn.report-page.summary.json' with { type: 'json' };
import { PivotNode } from './report/Pivot.tsx';
import { ReportAskNode } from './report/ReportAsk.tsx';
import { ReportPageNode } from './report/ReportPage.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';
import { useOpened } from './testing/opened.ts';
import { fixtureNode, readable } from './testing/reportFixture.ts';
import { ChildNodeContext } from './view-runtime/runtime.ts';

/** Keyboard and ARIA notes: the descriptor's `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/ReportPage',
  meta: { components: ['kn.report-page', 'kn.pivot', 'kn.report-ask'] },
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

/** What the report can be taken as (kn-dev spec p11/05 R27). */
export const Download: Story = () => {
  useOpened('kn-report-download');
  return <Page of={model(download, 3)} />;
};

/** A file that took longer than ten seconds: it is mailed, unless the reader waits. */
export const DownloadMailed: Story = () => <Page of={model(download, 7)} />;

/** The library's question (kn-dev spec p11/03 R40). */
export const Ask: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <ReportAskNode
      {...node('ask')}
      model={readable(fixtureNode(library, 'ask', 2).model as RenderModelReportAsk)}
      slots={{}}
    />
  </FakeBlocks>
);

/** Sent with nothing typed. */
export const AskNeeded: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <ReportAskNode
      {...node('ask')}
      model={readable(fixtureNode(library, 'ask').model as RenderModelReportAsk)}
      slots={{}}
    />
  </FakeBlocks>
);

/** Where asking is not set up, for the person who can set it up. */
export const AskSetup: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <ReportAskNode
      {...node('ask')}
      model={{ ask: null, setup: 'Asking for a report is off: no model is chosen (reports.ai.model).', create: null }}
      slots={{}}
    />
  </FakeBlocks>
);

/** The summary of the figures (R36), and the question under them (R43). */
export const Summary: Story = () => <Page of={model(summary, 8)} />;

export const SummaryWriting: Story = () => <Page of={model(summary, 5)} />;

export const SummaryOffer: Story = () => <Page of={model(summary, 11)} />;

export const SummaryCompact: Story = () => (
  <div style={{ maxWidth: 380 }}>
    <Page of={{ ...model(summary, 8), compact: true }} body={compact} />
  </div>
);

/** A draft while it is made, then beside its report (R41). */
export const DraftWorking: Story = () => <Page of={model(draft, 2)} />;

export const Draft: Story = () => <Page of={model(draft, 6)} />;

export const DraftQuestions: Story = () => (
  <div style={{ maxWidth: 380 }}>
    <Page of={model(questions, 3)} />
  </div>
);

export const DraftFailed: Story = () => {
  const of = model(draft, 2);
  const failed = {
    ...of.draft,
    status: 'failed',
    progress: null,
    stop: null,
    message: { tone: 'danger', text: 'The report was not understood. Say it in other words.' },
  };
  return <Page of={{ ...of, draft: failed as NonNullable<RenderModelReportPage['draft']> }} />;
};

/** What a figure's change is made of (R43). */
export const Changed: Story = () => <Page of={model(summary, 15)} />;
