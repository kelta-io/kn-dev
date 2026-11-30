import type { RenderModelAlert, RenderModelProgress, RenderModelStagePath, RenderModelTimeline } from '@kn/protocol';
import type { Story, StoryDefault } from '@ladle/react';
import { AccordionItemNode, AccordionNode } from './layout/Accordion.tsx';
import { AlertNode } from './layout/Alert.tsx';
import { CardNode } from './layout/Card.tsx';
import { TabNode, TabsNode } from './layout/Tabs.tsx';
import { ProgressNode } from './progress/Progress.tsx';
import { StagePathNode } from './stage-path/StagePath.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';
import { TimelineNode } from './timeline/Timeline.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/Layout',
  meta: {
    components: [
      'kn.tabs',
      'kn.tab',
      'kn.accordion',
      'kn.accordion-item',
      'kn.card',
      'kn.alert',
      'kn.stage-path',
      'kn.timeline',
      'kn.progress',
    ],
  },
} satisfies StoryDefault;

/** What a node gets besides its props and model: these stories draw fixed models, nothing reads. */
const node = (id: string, slots: Record<string, React.ReactNode> = {}) => ({
  testId: `view-node-${id}`,
  nodeId: id,
  slots,
  slotIds: {},
  on: {},
  dispatch: () => {},
  pending: false,
});

const text = (value: string) => <p className="m-0 text-sm">{value}</p>;

const ALERT: RenderModelAlert = {
  tone: 'warning',
  role: 'alert',
  toneLabel: 'Warning',
  dismissible: true,
  dismissLabel: 'Dismiss',
  dismissed: false,
};

const STAGES: RenderModelStagePath = {
  status: 'ready',
  steps: [
    { key: 'open', label: 'Open', status: 'complete' },
    { key: 'doing', label: 'Doing', status: 'current' },
    { key: 'review', label: 'Review', status: 'upcoming' },
    { key: 'done', label: 'Done', status: 'terminal' },
  ],
  currentIndex: 1,
  editable: true,
  busy: false,
  selected: 'review',
  moveLabel: 'Move to Review',
  label: 'Stage',
  stepOf: 'Doing · Step 2 of 4',
  statusTexts: { complete: 'completed', current: 'current', upcoming: 'not started', terminal: 'not started' },
  guidance: 'Check the work before the review.',
  errors: null,
  announcement: null,
};

const TIMELINE: RenderModelTimeline = {
  mode: 'source',
  data: 'ready',
  groups: [
    {
      day: '2026-03-31',
      label: 'Today',
      entries: [
        {
          key: 'a',
          time: '2026-03-31T09:00:00Z',
          allDay: false,
          title: 'Ticket opened',
          detail: 'By the portal',
          tone: 'info',
          timeText: '31 Mar 2026, 09:00',
          relative: '3 h ago',
          toneLabel: 'Information',
        },
      ],
    },
    {
      day: '2026-03-30',
      label: 'Yesterday',
      entries: [
        {
          key: 'b',
          time: '2026-03-30T15:00:00Z',
          allDay: false,
          title: 'Ticket closed',
          tone: 'success',
          timeText: '30 Mar 2026, 15:00',
          relative: '21 h ago',
          toneLabel: 'Success',
        },
      ],
    },
  ],
  more: { remaining: 3, invalid: 0 },
  label: 'Timeline',
  empty: false,
  emptyText: 'No activity yet.',
  moreLabel: 'Show more',
  selectable: false,
  selected: null,
};

const PROGRESS: RenderModelProgress = {
  state: 'determinate',
  fraction: '0.92',
  tone: 'danger',
  valueText: '92 %',
  toneText: 'Over the limit',
  invalidText: null,
  min: 0,
  max: 100,
  value: 92,
};

export const Default: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="flex max-w-3xl flex-col gap-4 p-4">
      <TabsNode
        {...node('tabs', {
          tabs: (
            <>
              <TabNode
                {...node('t1', { children: text('Summary panel') })}
                props={{ key: 'summary', label: 'Summary' }}
                model={{ selected: true }}
              />
              <TabNode
                {...node('t2', { children: text('List panel') })}
                props={{ key: 'list', label: 'List' }}
                model={{ selected: false }}
              />
            </>
          ),
        })}
        props={{ label: 'Task areas' }}
        model={{
          tabs: [
            { key: 'summary', label: 'Summary', badge: null, icon: null, node: 't1', selected: true },
            { key: 'list', label: 'List', badge: '3', icon: null, node: 't2', selected: false },
          ],
          selected: 'summary',
          selectLabel: 'Section',
        }}
      />
      <AccordionNode
        {...node('acc', {
          items: (
            <>
              <AccordionItemNode
                {...node('one', { children: text('Panel one') })}
                props={{ key: 'one', title: 'One', summary: '2 items' }}
                model={{ open: true, headingLevel: 3, region: true }}
              />
              <AccordionItemNode
                {...node('two')}
                props={{ key: 'two', title: 'Two' }}
                model={{ open: false, headingLevel: 3, region: true }}
              />
            </>
          ),
        })}
        props={{ label: 'Details' }}
        model={{ open: ['one'], regions: true }}
      />
      <CardNode
        {...node('card', { children: text('Card body') })}
        props={{ title: 'Open the home page', description: 'A card that links' }}
        model={{ link: { route: 'core.app', params: {} }, headingLevel: 3 }}
      />
      <AlertNode
        {...node('alert')}
        props={{ tone: 'warning', title: 'Quota nearly used', description: 'Clean up old files.' }}
        model={ALERT}
      />
      <StagePathNode {...node('path')} props={{ field: 'status' }} model={STAGES} />
      <TimelineNode {...node('tl')} props={{ source: 'recent' }} model={TIMELINE} />
      <ProgressNode
        {...node('quota')}
        props={{ label: 'Quota used', value: 92, semantics: 'meter' }}
        model={PROGRESS}
      />
      <ProgressNode {...node('ring')} props={{ label: 'Ring', value: 92, kind: 'ring' }} model={PROGRESS} />
    </div>
  </FakeBlocks>
);

export const Empty: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="flex max-w-3xl flex-col gap-4 p-4">
      <TimelineNode
        {...node('tl')}
        props={{ source: 'recent' }}
        model={{ ...TIMELINE, groups: [], empty: true, more: { remaining: 0, invalid: 0 } }}
      />
      <ProgressNode
        {...node('quota')}
        props={{ label: 'Quota used', value: null }}
        model={{
          ...PROGRESS,
          state: 'indeterminate',
          fraction: null,
          tone: 'neutral',
          valueText: '',
          toneText: null,
          value: null,
        }}
      />
    </div>
  </FakeBlocks>
);

export const Loading: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="flex max-w-3xl flex-col gap-4 p-4">
      <StagePathNode {...node('path')} props={{ field: 'status' }} model={{ status: 'loading' }} />
      <TimelineNode {...node('tl')} props={{ source: 'recent' }} model={{ mode: 'source', data: 'pending' }} />
    </div>
  </FakeBlocks>
);

export const Failed: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="flex max-w-3xl flex-col gap-4 p-4">
      <StagePathNode
        {...node('path')}
        props={{ field: 'stage' }}
        model={{ status: 'error', errorText: 'Something went wrong', retryLabel: 'Retry', label: 'Stage' }}
      />
      <TimelineNode {...node('tl')} props={{ source: 'recent' }} model={{ mode: 'source', data: 'error' }} />
    </div>
  </FakeBlocks>
);
