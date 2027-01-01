import type { Story, StoryDefault } from '@ladle/react';
import { useEffect } from 'react';
import { ReportBuilder } from './report-builder/ReportBuilder.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';
import { fakePort, START } from './testing/reportBuilder.ts';
import { ReportCore } from './testing/reportCore.tsx';

/** Keyboard and ARIA notes: the descriptor's `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/ReportBuilder',
  meta: { components: ['kn.report-builder', 'kn.report-page', 'kn.pivot'], nodes: ['kn.report-page', 'kn.pivot'] },
} satisfies StoryDefault;

const PORT = fakePort();
/** A value that cannot be worked out: what the checker says, and its way out. */
const WRONG = fakePort({
  check: async (definition) => ({
    ...(await PORT.check(definition, new AbortController().signal)),
    valid: false,
    problems: [
      {
        code: 'REPORT_FUNCTION_TYPE',
        severity: 'error',
        pointer: '/datasets/0/values/0/fn',
        detail: 'Amount cannot be counted this way.',
        hint: 'Choose another function.',
        fixes: [
          {
            label: 'Use the average',
            edits: [{ op: 'replace', path: '/datasets/0/values/0/fn', value: 'avg' }],
          },
        ],
      },
    ] as never,
  }),
});

/** Opens a part of the builder as a person would, once it is drawn. */
function useOpened(testId: string): void {
  useEffect(() => {
    const timer = setInterval(() => {
      const found = document.querySelector<HTMLElement>(`[data-testid="${testId}"]`);
      if (found === null) return;
      clearInterval(timer);
      found.focus();
      found.click();
    }, 20);
    return () => clearInterval(timer);
  }, [testId]);
}

export const Data: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <ReportCore>
      <div className="p-4">
        <ReportBuilder port={PORT} report="rpt_1" />
      </div>
    </ReportCore>
  </FakeBlocks>
);

export const Chip: Story = () => {
  useOpened('kn-report-builder-chip');
  return <Data />;
};

export const Filters: Story = () => {
  useOpened('kn-report-builder-edit-filters');
  return <Data />;
};

export const Layout: Story = () => {
  useOpened('kn-report-builder-layout');
  return <Data />;
};

export const Problems: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <ReportCore>
      <div className="p-4">
        <ReportBuilder port={WRONG} report="rpt_1" />
      </div>
    </ReportCore>
  </FakeBlocks>
);

export const NewReport: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="p-4">
      <ReportBuilder port={PORT} />
    </div>
  </FakeBlocks>
);

export const Empty: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <ReportCore>
      <div className="p-4">
        <ReportBuilder
          port={fakePort({
            load: async () => ({
              ...(await PORT.load('rpt_1')),
              written: {
                title: 'Nothing yet',
                description: null,
                definition: { ...START, datasets: [{ key: 'orders', collection: 'orders', values: [] }] } as never,
              },
            }),
          })}
          report="rpt_1"
        />
      </div>
    </ReportCore>
  </FakeBlocks>
);
