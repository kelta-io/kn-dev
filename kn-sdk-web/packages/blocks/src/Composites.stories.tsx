import type { RenderModelDashboard, RenderModelSplitView, RenderModelWizard } from '@kn/protocol';
import type { Story, StoryDefault } from '@ladle/react';
import { DashboardNode, DashboardTileNode } from './dashboard/Dashboard.tsx';
import { SplitViewNode } from './split-view/SplitView.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';
import { WizardNode, WizardStepNode } from './wizard/Wizard.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/Composites',
  meta: { components: ['kn.wizard', 'kn.wizard-step', 'kn.split-view', 'kn.dashboard', 'kn.dashboard-tile'] },
} satisfies StoryDefault;

const node = (id: string) => ({
  testId: `view-node-${id}`,
  nodeId: id,
  slots: {},
  slotIds: {},
  on: {},
  dispatch: () => {},
  pending: false,
});

const WIZARD: RenderModelWizard = {
  steps: [
    { key: 'basics', node: 's1', title: 'Basics', state: 'done' },
    { key: 'details', node: 's2', title: 'Details', state: 'current' },
    { key: 'review', node: 's3', title: 'Review', state: 'upcoming' },
  ],
  index: 1,
  count: 3,
  key: 'details',
  title: 'Details',
  first: false,
  last: false,
  invalid: [],
  message: null,
  refused: false,
};

export const Wizard: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <WizardNode
      {...node('wizard')}
      props={{ label: 'New task' }}
      model={WIZARD}
      slots={{
        steps: (
          <WizardStepNode
            {...node('s2')}
            props={{ key: 'details', title: 'Details', description: 'How long it takes.' }}
            model={{ index: 1, count: 3 }}
            slots={{ children: <p>The step's controls.</p> }}
          />
        ),
      }}
    />
  </FakeBlocks>
);

const SPLIT: RenderModelSplitView = {
  selected: false,
  compact: { pane: 'primary' },
  medium: { ratio: 0.4, resizable: false },
  expanded: { ratio: 0.35, resizable: true },
  percent: 35,
  min: 20,
  max: 60,
  collapsed: false,
  unsaved: false,
};

export const SplitView: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <SplitViewNode
      {...node('split')}
      props={{ primaryLabel: 'Tasks', detailLabel: 'Task', emptyTitle: 'Choose a task' }}
      model={SPLIT}
      slots={{ primary: <p>The list.</p> }}
    />
  </FakeBlocks>
);

const DASHBOARD: RenderModelDashboard = {
  columns: { compact: 2, medium: 2, expanded: 4 },
  placements: {
    compact: [
      { key: 'open', column: 1, row: 1, span: 1, rows: 1 },
      { key: 'chart', column: 1, row: 2, span: 2, rows: 2 },
    ],
    medium: [
      { key: 'open', column: 1, row: 1, span: 1, rows: 1 },
      { key: 'chart', column: 1, row: 2, span: 2, rows: 2 },
    ],
    expanded: [
      { key: 'open', column: 1, row: 1, span: 1, rows: 1 },
      { key: 'chart', column: 2, row: 1, span: 3, rows: 2 },
    ],
  },
};

export const Dashboard: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <DashboardNode
      {...node('board')}
      props={{ title: 'Support' }}
      model={DASHBOARD}
      slots={{
        tiles: (
          <>
            <DashboardTileNode
              {...node('open')}
              props={{ title: 'Open' }}
              model={{ title: 'Open' }}
              slots={{ child: <p>12</p> }}
            />
            <DashboardTileNode
              {...node('chart')}
              props={{ title: 'Tickets per hour', span: 3, rows: 2 }}
              model={{ title: 'Tickets per hour' }}
              slots={{ child: <p>A chart.</p> }}
            />
          </>
        ),
      }}
    />
  </FakeBlocks>
);
