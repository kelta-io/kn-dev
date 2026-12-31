import type { RenderModelPivot, RenderModelPivotRow } from '@kn/protocol';
import type { Story, StoryDefault } from '@ladle/react';
import type { ReactNode } from 'react';
import wide from './report/conformance/kn.pivot.json' with { type: 'json' };
import shading from './report/conformance/kn.pivot.shading.json' with { type: 'json' };
import compact from './report/conformance/kn.report-page.compact.json' with { type: 'json' };
import { PivotNode } from './report/Pivot.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';
import { fixtureNode, readable } from './testing/reportFixture.ts';

/** Keyboard and ARIA notes: the descriptor's `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/Pivot',
  meta: { components: ['kn.pivot'] },
} satisfies StoryDefault;

type Ready = Extract<RenderModelPivot, { data: 'ready' }>;

const model = (fixture: unknown, steps?: number): Ready =>
  readable(fixtureNode(fixture, 'cross', steps).model as Ready);

function Block({ of }: { readonly of: RenderModelPivot }): ReactNode {
  return (
    <FakeBlocks server={sampleServer()}>
      <PivotNode
        testId="view-node-pivot"
        nodeId="pivot"
        props={{}}
        model={of}
        slots={{}}
        slotIds={{}}
        on={{}}
        dispatch={() => {}}
        pending={false}
      />
    </FakeBlocks>
  );
}

export const Default: Story = () => <Block of={{ ...model(wide, 4), title: 'Sales by region' }} />;

/** Five steps of one color per direction; every cell keeps its figure. */
export const Shaded: Story = () => {
  const of = model(shading);
  const rows = of.rows.map((row, at) => ({
    ...row,
    cells: row.cells.map((cell, index) =>
      cell === null || row.kind !== 'group'
        ? cell
        : { ...cell, shade: { hue: index === 0 ? ('down' as const) : ('up' as const), step: (at % 5) + 1 } },
    ),
  }));
  return <Block of={{ ...of, rows }} />;
};

/** Only the rows in view are in the page. */
export const Long: Story = () => {
  const of = model(wide, 4);
  const first = of.rows[0] as RenderModelPivotRow;
  const rows = Array.from({ length: 5000 }, (_, at) => ({
    ...first,
    key: `r${at}`,
    heads: [`Region ${Math.floor(at / 10) + 1}`, `Town ${at + 1}`],
  }));
  return <Block of={{ ...of, rows }} />;
};

export const Compact: Story = () => (
  <div style={{ maxWidth: 380 }}>
    <Block of={model(compact)} />
  </div>
);

export const Empty: Story = () => (
  <Block of={{ ...model(wide, 4), empty: 'Nothing matches these choices.', rows: [], outline: [] }} />
);

export const Loading: Story = () => <Block of={{ data: 'pending', label: 'Sales' }} />;

export const Failed: Story = () => <Block of={{ data: 'error', label: 'Sales' }} />;
